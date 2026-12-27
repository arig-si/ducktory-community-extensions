use std::{fs, os::unix::fs::symlink, path::PathBuf, sync::Arc};

use axum::Router;
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

use crate::{Service, moli::Moli, page::LONGEST_ANSWERED};

const EXTENSION_KEY: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG";
const URL: &str = "https://ducks.example/molting";

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A stand-in for the Moli binary that ends every run the same way.
struct StandIn {
    folder: TempDir,
}

impl StandIn {
    fn ending(status: i32, stdout: &str, stderr: &str) -> Self {
        let stand_in = Self {
            folder: TempDir::new().unwrap(),
        };
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/moli.sh");
        symlink(script, stand_in.file("")).unwrap();
        fs::write(stand_in.file(".status"), status.to_string()).unwrap();
        fs::write(stand_in.file(".stdout"), stdout).unwrap();
        fs::write(stand_in.file(".stderr"), stderr).unwrap();
        stand_in
    }

    /// As Moli ends when it has rendered a page.
    fn rendering(title: &str, html: &str) -> Self {
        let dump = json!({
            "final_url": URL, "status": 200, "title": title, "headers": [], "redirect_chain": [],
            "html": html,
        });
        Self::ending(0, &dump.to_string(), "")
    }

    fn file(&self, suffix: &str) -> PathBuf {
        self.folder.path().join(format!("moli{suffix}"))
    }

    fn kept(&self, suffix: &str) -> Vec<String> {
        let kept = fs::read_to_string(self.file(suffix)).unwrap();
        kept.lines().map(str::to_owned).collect()
    }

    /// A connection as Matara makes it, and the Extension's answer to `initialize`.
    async fn connect(&self) -> (Socket, Value) {
        let state = Arc::new(Service::new(EXTENSION_KEY.into(), Moli::new(self.file(""))));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = crate::router(state, Router::new());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let mut request = format!("ws://{address}/matara")
            .into_client_request()
            .unwrap();
        let bearer = format!("Bearer {EXTENSION_KEY}").parse().unwrap();
        request.headers_mut().insert("authorization", bearer);
        let (mut socket, _) = connect_async(request).await.unwrap();
        let initialize = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}});
        let answer = exchange(&mut socket, initialize).await;
        (socket, answer["result"].clone())
    }

    /// Asks for a page as Matara does. Answers `workbench/exec` as a Workbench would, and gives
    /// back the answer with what the commands were given on standard input.
    async fn fetch(&self, url: &str) -> (Value, String) {
        let (mut socket, _) = self.connect().await;
        let params = json!({"workbenchId": "wb_1", "url": url, "provider": "moli"});
        let request = json!({"jsonrpc": "2.0", "id": 2, "method": "web/fetch", "params": params});
        let mut message = exchange(&mut socket, request).await;
        let mut written = String::new();
        while message["method"] == "workbench/exec" {
            assert_eq!(message["params"]["workbenchId"], "wb_1");
            written.push_str(message["params"]["stdin"].as_str().unwrap());
            let result = json!({"exitCode": 0, "stdout": "", "stderr": "", "truncated": false});
            let reply = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
            message = exchange(&mut socket, reply).await;
        }
        (message, written)
    }
}

async fn exchange(socket: &mut Socket, message: Value) -> Value {
    socket
        .send(Message::text(message.to_string()))
        .await
        .unwrap();
    let frame = socket.next().await.unwrap().unwrap();
    serde_json::from_str(&frame.into_text().unwrap()).unwrap()
}

#[tokio::test]
async fn the_extension_offers_page_reading_without_settings() {
    let (mut socket, initialized) = StandIn::ending(0, "", "").connect().await;
    assert_eq!(
        initialized,
        json!({"protocolVersion": 1, "hooks": [], "title": "Moli", "webProviders": true})
    );
    let request = json!({"jsonrpc": "2.0", "id": 2, "method": "webProvider/list", "params": {}});
    assert_eq!(
        exchange(&mut socket, request).await["result"],
        json!({"providers": [{"name": "moli", "search": false, "fetch": true}]})
    );
}

#[tokio::test]
async fn an_agent_reads_a_page_through_matara() {
    let moli = StandIn::rendering("Molting in ducks", include_str!("tests/article.html"));
    let (answer, _) = moli.fetch(URL).await;
    assert_eq!(answer["result"]["title"], "Molting in ducks");
    let text = answer["result"]["text"].as_str().unwrap();
    assert!(text.starts_with("Ducks replace their feathers in late summer."));
    assert!(!text.contains("About us") && !text.contains("Copyright"));
}

#[tokio::test]
async fn the_browser_runs_with_its_safety_switches_and_an_empty_environment() {
    let moli = StandIn::rendering("Molting in ducks", include_str!("tests/article.html"));
    moli.fetch(URL).await;
    assert_eq!(
        moli.kept(".arguments"),
        [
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
            URL,
        ]
    );
    let environment = moli.kept(".environment");
    assert!(std::env::var("HOME").is_ok());
    assert!(!environment.iter().any(|line| line.starts_with("HOME=")));
    assert!(!environment.iter().any(|line| line.contains("PROXY")));
}

#[tokio::test]
async fn a_long_page_goes_into_a_file_in_the_workbench() {
    let paragraph = "<p>Ducks replace their feathers in late summer, one feather at a time.</p>";
    let html = format!(
        "<html><body><article>{}</article></body></html>",
        paragraph.repeat(LONGEST_ANSWERED / 60)
    );
    let (answer, written) = StandIn::rendering("Molting", &html).fetch(URL).await;
    let path = answer["result"]["path"].as_str().unwrap();
    assert!(path.starts_with("web/ducks.example-") && path.ends_with(".md"));
    assert_eq!(answer["result"]["text"], Value::Null);
    let text = String::from_utf8(STANDARD.decode(written).unwrap()).unwrap();
    assert!(text.len() > LONGEST_ANSWERED);
    assert!(text.starts_with("Ducks replace their feathers"));
}

#[tokio::test]
async fn a_page_that_fails_gives_the_agent_the_reason() {
    let not_found = "Error: failed to fetch `https://ducks.example/molting`\nReason: final main document returned HTTP status 404 at `https://ducks.example/molting`\n";
    let file = json!({"final_url": URL, "status": 200, "title": null, "html": null, "body_base64": "JVBERg=="});
    for (moli, message) in [
        (
            StandIn::ending(22, "", not_found),
            "Could not read https://ducks.example/molting: final main document returned HTTP status 404 at `https://ducks.example/molting`",
        ),
        (
            StandIn::ending(1, "", ""),
            "Could not read https://ducks.example/molting: the browser stopped without a reason",
        ),
        (
            StandIn::ending(0, &file.to_string(), ""),
            "Could not read https://ducks.example/molting: it is a file, not a web page.",
        ),
        (
            StandIn::rendering("Empty", "<html><body></body></html>"),
            "Could not read https://ducks.example/molting: the page has no text.",
        ),
    ] {
        let (answer, _) = moli.fetch(URL).await;
        assert_eq!(answer["error"]["message"], message);
    }
}

#[tokio::test]
async fn an_address_that_is_not_a_web_page_never_reaches_the_browser() {
    let moli = StandIn::rendering("Secrets", "<html><body><p>root</p></body></html>");
    for url in ["file:///etc/passwd", "--eval=1", "ducks.example"] {
        let (answer, _) = moli.fetch(url).await;
        assert_eq!(
            answer["error"]["message"],
            format!("Could not read {url}: a page's address starts with http:// or https://.")
        );
    }
    assert!(!moli.file(".arguments").exists());
}
