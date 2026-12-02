//! Browser automation contract (documented at `contracts/automation/v1.md`):
//! an [`AutomationDriver`] trait for connecting to the user's own installed
//! Chrome or Edge over the Chrome DevTools Protocol, navigating, filling
//! fields, clicking, and reading page state. [`ChromiumoxideDriver`] is the
//! real implementation; [`FakeDriver`] is an in-memory stand-in for tests
//! that don't need a real browser.

use std::collections::HashMap;
use std::path::PathBuf;

use async_trait::async_trait;

/// `cargo test` runs tests in parallel by default; launching several real
/// browser instances at once has been observed to make the launch itself
/// fail (profile/port contention). Every test anywhere in this crate that
/// launches a real browser must acquire this lock first, to serialize just
/// that part across modules.
#[cfg(test)]
pub(crate) static BROWSER_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug)]
pub enum AutomationError {
    /// Neither Chrome nor Edge could be found installed on this machine.
    BrowserNotFound,
    /// The underlying CDP/chromiumoxide call failed.
    Cdp(chromiumoxide::error::CdpError),
    /// No element was clicked within the selector picker's timeout.
    PickerTimedOut,
}

impl std::fmt::Display for AutomationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AutomationError::BrowserNotFound => {
                write!(f, "no installed Chrome or Edge was found on this machine")
            }
            AutomationError::Cdp(e) => write!(f, "browser automation error: {e}"),
            AutomationError::PickerTimedOut => {
                write!(f, "no element was clicked before the selector picker timed out")
            }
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

        // T14, AC-2: Windows (and other OSes) can suppress a newly
        // launched process's window from stealing focus -- this
        // environment's own GUI automation is a known example (see
        // project memory). Explicitly bringing the page to the front over
        // CDP, rather than relying on whatever the OS grants a fresh
        // window by default, is what makes "visible" actually mean
        // "in front of whatever else is open" every time.
        page.bring_to_front().await.map_err(AutomationError::from)?;

        Ok(Self {
            _browser: browser,
            page,
            _handler: join_handle,
        })
    }

    /// Opens (or reuses the current page to visit) `url`, ready for picking.
    pub async fn open(&self, url: &str) -> Result<(), AutomationError> {
        self.page.goto(url).await?;
        Ok(())
    }

    /// Injects a hover-highlight + click-capture script (per
    /// `contracts/selectors/v1.md`) and waits for the user to click an
    /// element on the live page, returning a CSS selector for it.
    ///
    /// Takes `&self` (every `chromiumoxide::Page` method does): callers may
    /// run this concurrently with other page interactions on the same
    /// driver, which the tests rely on to simulate a click.
    pub async fn pick_selector(&self, timeout: std::time::Duration) -> Result<String, AutomationError> {
        use chromiumoxide::cdp::js_protocol::runtime::{AddBindingParams, EventBindingCalled};
        use futures::StreamExt;

        const BINDING_NAME: &str = "__aergiaReportSelector";

        let mut listener = self.page.event_listener::<EventBindingCalled>().await?;
        self.page.execute(AddBindingParams::new(BINDING_NAME)).await?;
        self.page.evaluate(PICKER_SCRIPT).await?;

        let wait_for_click = async {
            while let Some(event) = listener.next().await {
                if event.name == BINDING_NAME {
                    return Some(event.payload.clone());
                }
            }
            None
        };

        match tokio::time::timeout(timeout, wait_for_click).await {
            Ok(Some(selector)) => Ok(selector),
            _ => Err(AutomationError::PickerTimedOut),
        }
    }
}

/// Highlights the hovered element and, on the next click, computes a CSS
/// selector for it and reports it back to Rust via the `__aergiaReportSelector`
/// binding, then removes itself. Prevents the click's default action (e.g.
/// submitting a form) so picking a button doesn't actually trigger it.
const PICKER_SCRIPT: &str = r#"
(function () {
  let highlighted = null;

  function cssSelector(el) {
    if (el.id) return '#' + el.id;
    const path = [];
    while (el && el.nodeType === 1 && path.length < 5) {
      let part = el.tagName.toLowerCase();
      if (typeof el.className === 'string' && el.className.trim()) {
        part += '.' + el.className.trim().split(/\s+/).join('.');
      }
      path.unshift(part);
      el = el.parentElement;
    }
    return path.join(' > ');
  }

  function onMove(e) {
    if (highlighted) highlighted.style.outline = '';
    highlighted = e.target;
    highlighted.style.outline = '2px solid #ff3366';
  }

  function onClick(e) {
    e.preventDefault();
    e.stopPropagation();
    document.removeEventListener('mousemove', onMove, true);
    document.removeEventListener('click', onClick, true);
    if (highlighted) highlighted.style.outline = '';
    window.__aergiaReportSelector(cssSelector(e.target));
  }

  document.addEventListener('mousemove', onMove, true);
  document.addEventListener('click', onClick, true);
})();
"#;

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
        let _guard = BROWSER_TEST_LOCK.lock().await;
        let mut driver = ChromiumoxideDriver::launch()
            .await
            .expect("should launch and connect to the installed browser");
        driver.navigate("about:blank").await.unwrap();
        let url = driver.current_url().await.expect("should read the page url");
        assert!(!url.is_empty());
    }

    /// Real end-to-end check (T14, AC-1/AC-3): Chrome's own `navigator.userAgent`
    /// names itself "HeadlessChrome" when launched with `--headless` --
    /// the only way that could appear here is if something re-enabled
    /// headless mode despite `launch`'s hardcoded `.with_head()`, so this
    /// is a direct regression guard against that, not just a compile-time
    /// check that the right builder method was called.
    #[tokio::test]
    async fn launches_in_a_non_headless_window() {
        if find_installed_browser().is_none() {
            eprintln!("no installed Chrome/Edge found, skipping live browser test");
            return;
        }
        let _guard = BROWSER_TEST_LOCK.lock().await;
        let driver = ChromiumoxideDriver::launch()
            .await
            .expect("should launch and connect to the installed browser");

        let user_agent: String = driver
            .page
            .evaluate("navigator.userAgent")
            .await
            .expect("should evaluate navigator.userAgent")
            .into_value()
            .expect("navigator.userAgent should be a string");

        assert!(
            !user_agent.contains("Headless"),
            "expected a visible (non-headless) browser, got user agent: {user_agent}"
        );
    }

    /// Real end-to-end check for the selector picker (T12, AC-1): drives a
    /// real chromiumoxide-launched browser against an inline test page and
    /// triggers the capture with a genuine CDP-dispatched click (the same
    /// mechanism a real user's click produces from the page's point of
    /// view) rather than simulated OS-level input, which is unreliable in
    /// this environment (see the project memory from T08/T09).
    #[tokio::test]
    async fn pick_selector_captures_a_clicked_elements_css_selector() {
        if find_installed_browser().is_none() {
            eprintln!("no installed Chrome/Edge found, skipping live browser test");
            return;
        }
        let _guard = BROWSER_TEST_LOCK.lock().await;
        let driver = ChromiumoxideDriver::launch()
            .await
            .expect("should launch and connect to the installed browser");
        driver
            .open("data:text/html,<html><body><button id=\"submit-btn\">Submit</button></body></html>")
            .await
            .expect("should navigate to the test page");

        let (selector_result, click_result) = tokio::join!(
            driver.pick_selector(std::time::Duration::from_secs(10)),
            async {
                // Give the injected picker script a moment to attach its listeners.
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                let element = driver.page.find_element("#submit-btn").await?;
                element.click().await?;
                Ok::<(), chromiumoxide::error::CdpError>(())
            }
        );

        click_result.expect("the synthetic CDP click should succeed");
        let selector = selector_result.expect("should capture a selector before timing out");
        assert_eq!(selector, "#submit-btn");
    }

    #[tokio::test]
    async fn pick_selector_times_out_when_nothing_is_clicked() {
        if find_installed_browser().is_none() {
            eprintln!("no installed Chrome/Edge found, skipping live browser test");
            return;
        }
        let _guard = BROWSER_TEST_LOCK.lock().await;
        let driver = ChromiumoxideDriver::launch()
            .await
            .expect("should launch and connect to the installed browser");
        driver
            .open("data:text/html,<html><body>nothing to click</body></html>")
            .await
            .expect("should navigate to the test page");

        let result = driver.pick_selector(std::time::Duration::from_millis(500)).await;
        assert!(matches!(result, Err(AutomationError::PickerTimedOut)));
    }
}
