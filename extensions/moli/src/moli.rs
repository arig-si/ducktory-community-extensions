use std::{path::PathBuf, process::Stdio, time::Duration};

use ducktory_extension_sdk::RpcError;
use serde::Deserialize;
use tokio::{process::Command, sync::Semaphore, time::timeout};
use url::Url;

/// A browser takes about 100 MB while it reads a page.
const BROWSERS_AT_ONCE: usize = 4;
/// Matara waits two minutes for the answer, and a long page is still to be written after this.
const LIMIT: Duration = Duration::from_secs(60);

const ARGUMENTS: [&str; 15] = [
    "fetch",
    "--dump",
    "json",
    "--fail",
    "--wait",
    "networkidle",
    "--timeout-ms",
    "30000",
    "--http-connect-timeout",
    "10000",
    "--http-max-response-size",
    "10000000",
    "--block-private-networks",
    "--block-host-file-access",
    "--",
];

pub(crate) struct Moli {
    binary: PathBuf,
    browsers: Semaphore,
}

/// A page as the browser left it once its scripts ran.
pub(crate) struct Rendered {
    pub url: String,
    pub title: String,
    pub html: String,
}

#[derive(Deserialize)]
struct Dump {
    final_url: String,
    title: Option<String>,
    html: Option<String>,
}

impl Moli {
    pub fn new(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            browsers: Semaphore::new(BROWSERS_AT_ONCE),
        }
    }

    /// Runs the browser once for the page, with nothing of the Extension's environment, so no
    /// proxy setting and no key reaches it.
    pub async fn render(&self, url: &str) -> Result<Rendered, RpcError> {
        let address = Url::parse(url)
            .ok()
            .filter(|address| matches!(address.scheme(), "http" | "https"))
            .ok_or_else(|| {
                RpcError::invalid_params(format!(
                    "Could not read {url}: a page's address starts with http:// or https://."
                ))
            })?;
        let failed = |reason: &str| RpcError::internal(format!("Could not read {url}: {reason}"));

        let _browser = self.browsers.acquire().await;
        let run = Command::new(&self.binary)
            .args(ARGUMENTS)
            .arg(address.as_str())
            .env_clear()
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = match timeout(LIMIT, run).await {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => {
                tracing::error!("Could not run Moli: {error}");
                return Err(failed("the browser did not start."));
            }
            Err(_) => {
                return Err(failed(&format!(
                    "the page did not load within {} seconds.",
                    LIMIT.as_secs()
                )));
            }
        };
        if !output.status.success() {
            return Err(failed(&reason(&String::from_utf8_lossy(&output.stderr))));
        }
        let Ok(dump) = serde_json::from_slice::<Dump>(&output.stdout) else {
            return Err(failed(&reason(&String::from_utf8_lossy(&output.stderr))));
        };
        let html = dump
            .html
            .ok_or_else(|| failed("it is a file, not a web page."))?;
        Ok(Rendered {
            url: dump.final_url,
            title: dump.title.unwrap_or_default(),
            html,
        })
    }
}

/// Moli's own reason, which names the status, the blocked address or the size limit.
fn reason(stderr: &str) -> String {
    let lines = || {
        stderr
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
    };
    lines()
        .find_map(|line| line.strip_prefix("Reason: "))
        .or_else(|| lines().next_back())
        .unwrap_or("the browser stopped without a reason")
        .into()
}
