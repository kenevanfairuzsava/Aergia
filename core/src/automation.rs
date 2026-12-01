//! Browser automation contract (documented at `contracts/automation/v1.md`):
//! an [`AutomationDriver`] trait for connecting to the user's own installed
//! Chrome or Edge over the Chrome DevTools Protocol, navigating, filling
//! fields, clicking, and reading page state. [`ChromiumoxideDriver`] is the
//! real implementation; [`FakeDriver`] is an in-memory stand-in for tests
//! that don't need a real browser.

use std::collections::HashMap;
use std::path::PathBuf;

use async_trait::async_trait;

#[derive(Debug)]
pub enum AutomationError {
    /// Neither Chrome nor Edge could be found installed on this machine.
    BrowserNotFound,
    /// The underlying CDP/chromiumoxide call failed.
    Cdp(chromiumoxide::error::CdpError),
}

impl std::fmt::Display for AutomationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AutomationError::BrowserNotFound => {
                write!(f, "no installed Chrome or Edge was found on this machine")
            }
            AutomationError::Cdp(e) => write!(f, "browser automation error: {e}"),
        }
    }
}

impl std::error::Error for AutomationError {}

impl From<chromiumoxide::error::CdpError> for AutomationError {
    fn from(e: chromiumoxide::error::CdpError) -> Self {
        AutomationError::Cdp(e)
    }
}

/// One attendance-automation step set: connect, navigate, fill, click, and
/// read page state. The browser driver (T13) and selector tooling (T12)
/// build against this, not against chromiumoxide directly.
#[async_trait]
pub trait AutomationDriver: Send {
    async fn navigate(&mut self, url: &str) -> Result<(), AutomationError>;
    async fn fill(&mut self, selector: &str, value: &str) -> Result<(), AutomationError>;
    async fn click(&mut self, selector: &str) -> Result<(), AutomationError>;
    /// Reads the visible text of the element matching `selector`.
    async fn read_text(&mut self, selector: &str) -> Result<String, AutomationError>;
    /// The page's current URL, used for pre-/post-run verification.
    async fn current_url(&mut self) -> Result<String, AutomationError>;
}

/// Finds the user's installed browser executable: Chrome first, then Edge.
/// Never downloads or points at a bundled Chromium binary.
pub fn find_installed_browser() -> Option<PathBuf> {
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);

    let bases = [program_files, program_files_x86, local_app_data];

    let chrome = bases
        .iter()
        .flatten()
        .map(|base| base.join("Google").join("Chrome").join("Application").join("chrome.exe"));
    let edge = bases
        .iter()
        .flatten()
        .map(|base| base.join("Microsoft").join("Edge").join("Application").join("msedge.exe"));

    chrome.chain(edge).find(|p| p.exists())
}

/// Real [`AutomationDriver`] backed by chromiumoxide, driving the user's own
/// installed Chrome or Edge over CDP in a visible (non-headless) window.
pub struct ChromiumoxideDriver {
    _browser: chromiumoxide::Browser,
    page: chromiumoxide::Page,
    _handler: tokio::task::JoinHandle<()>,
}

impl ChromiumoxideDriver {
    pub async fn launch() -> Result<Self, AutomationError> {
        use futures::StreamExt;

        let executable = find_installed_browser().ok_or(AutomationError::BrowserNotFound)?;

        let config = chromiumoxide::BrowserConfig::builder()
            .chrome_executable(executable)
            .with_head()
            .build()
            .map_err(|_| AutomationError::BrowserNotFound)?;

        let (browser, mut handler) = chromiumoxide::Browser::launch(config)
            .await
            .map_err(AutomationError::from)?;

        let join_handle = tokio::spawn(async move {
            while handler.next().await.is_some() {}
        });

        let page = browser
            .new_page("about:blank")
            .await
            .map_err(AutomationError::from)?;

        Ok(Self {
            _browser: browser,
            page,
            _handler: join_handle,
        })
    }
}

#[async_trait]
impl AutomationDriver for ChromiumoxideDriver {
    async fn navigate(&mut self, url: &str) -> Result<(), AutomationError> {
        self.page.goto(url).await?;
        Ok(())
    }

    async fn fill(&mut self, selector: &str, value: &str) -> Result<(), AutomationError> {
        let element = self.page.find_element(selector).await?;
        element.click().await?;
        element.type_str(value).await?;
        Ok(())
    }

    async fn click(&mut self, selector: &str) -> Result<(), AutomationError> {
        self.page.find_element(selector).await?.click().await?;
        Ok(())
    }

    async fn read_text(&mut self, selector: &str) -> Result<String, AutomationError> {
        let element = self.page.find_element(selector).await?;
        Ok(element.inner_text().await?.unwrap_or_default())
    }

    async fn current_url(&mut self) -> Result<String, AutomationError> {
        Ok(self.page.url().await?.unwrap_or_default())
    }
}

/// In-memory [`AutomationDriver`] for unit tests that don't need a real
/// browser: records every call and lets tests seed `read_text` responses.
#[derive(Default)]
pub struct FakeDriver {
    pub current_url: String,
    pub texts: HashMap<String, String>,
    pub calls: Vec<String>,
}

#[async_trait]
impl AutomationDriver for FakeDriver {
    async fn navigate(&mut self, url: &str) -> Result<(), AutomationError> {
        self.current_url = url.to_string();
        self.calls.push(format!("navigate:{url}"));
        Ok(())
    }

    async fn fill(&mut self, selector: &str, value: &str) -> Result<(), AutomationError> {
        self.texts.insert(selector.to_string(), value.to_string());
        self.calls.push(format!("fill:{selector}={value}"));
        Ok(())
    }

    async fn click(&mut self, selector: &str) -> Result<(), AutomationError> {
        self.calls.push(format!("click:{selector}"));
        Ok(())
    }

    async fn read_text(&mut self, selector: &str) -> Result<String, AutomationError> {
        Ok(self.texts.get(selector).cloned().unwrap_or_default())
    }

    async fn current_url(&mut self) -> Result<String, AutomationError> {
        Ok(self.current_url.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fake_driver_records_calls_and_state() {
        let mut driver = FakeDriver::default();
        driver.navigate("https://example.com").await.unwrap();
        driver.fill("#username", "alice").await.unwrap();
        driver.click("#submit").await.unwrap();

        assert_eq!(driver.current_url().await.unwrap(), "https://example.com");
        assert_eq!(driver.read_text("#username").await.unwrap(), "alice");
        assert_eq!(
            driver.calls,
            vec![
                "navigate:https://example.com",
                "fill:#username=alice",
                "click:#submit",
            ]
        );
    }

    #[test]
    fn finds_an_installed_browser_on_this_machine() {
        let found = find_installed_browser();
        assert!(
            found.is_some(),
            "expected Chrome or Edge to be installed on the dev/CI machine"
        );
    }

    /// Real end-to-end check: launches the installed browser over CDP and
    /// confirms we're actually connected, satisfying AC-2 with a live
    /// browser rather than a compile-time check only.
    #[tokio::test]
    async fn chromiumoxide_driver_can_launch_and_connect_to_installed_browser() {
        if find_installed_browser().is_none() {
            eprintln!("no installed Chrome/Edge found, skipping live browser test");
            return;
        }
        let mut driver = ChromiumoxideDriver::launch()
            .await
            .expect("should launch and connect to the installed browser");
        driver.navigate("about:blank").await.unwrap();
        let url = driver.current_url().await.expect("should read the page url");
        assert!(!url.is_empty());
    }
}
