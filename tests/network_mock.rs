//! Exa's real HTTP transport, isolated from every external service.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn request(stream: &mut TcpStream) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let count = stream.read(&mut buffer).unwrap();
        assert!(count > 0, "connection closed before a complete request");
        bytes.extend_from_slice(&buffer[..count]);
        if let Some(end) = bytes.windows(4).position(|s| s == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&bytes[..end + 4]);
            let length = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(str::to_string)
                })
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap();
            if bytes.len() >= end + 4 + length {
                break;
            }
        }
        assert!(bytes.len() < 1024 * 1024, "unexpectedly large request");
    }
    String::from_utf8(bytes).unwrap()
}

#[test]
fn a_real_http_429_sends_one_request_with_no_automatic_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok((mut stream, _)) = listener.accept() {
                let text = request(&mut stream);
                captured.lock().unwrap().push(text);
                stream.write_all(
                    b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 2\r\nRetry-After: 0\r\nConnection: close\r\n\r\n{}",
                ).unwrap();
                continue;
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    // Nonblocking accepts let the server observe whether a retry appears after
    // the first response. It never calls any external endpoint.
    let output = Command::new(env!("CARGO_BIN_EXE_faultvet"))
        .args(["diagnose", "--json"])
        .env("EXA_API_KEY", "test-only-key")
        .env("EXA_ENDPOINT", format!("http://{address}/search"))
        .env("FAULTVET_TEST_HTTP", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write as _;
            child.stdin.take().unwrap().write_all(
                b"Error [ERR_MODULE_NOT_FOUND]: Cannot find package 'lodash'\n    at /home/test/app/node_modules/lodash/index.js:1:1\n",
            )?;
            child.wait_with_output()
        })
        .unwrap();
    server.join().unwrap();
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success());
    assert!(text.contains("HTTP 429"), "{text}");
    assert!(text.contains("Retry shortly"), "{text}");
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1, "{requests:?}");
    let request = &requests[0];
    assert!(
        request.starts_with("POST /search HTTP/1.1\r\n"),
        "{request}"
    );
    assert!(
        request
            .to_ascii_lowercase()
            .contains("x-api-key: test-only-key"),
        "{request}"
    );
    assert!(!request.contains("/home/test"), "{request}");
    let body: serde_json::Value =
        serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(body["contents"]["highlights"]["maxCharacters"], 600);
    assert!(body["contents"]["highlights"].get("numSentences").is_none());
    assert!(body["contents"]["highlights"]
        .get("highlightsPerUrl")
        .is_none());
    if let Ok(dir) = std::env::var("FAULTVET_EVIDENCE_DIR") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("429-request.txt"), request).unwrap();
        std::fs::write(dir.join("429-stderr.txt"), &text).unwrap();
        std::fs::write(
            dir.join("429-result.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "endpoint": "local loopback mock; never api.exa.ai",
                "transport": "real reqwest; FAULTVET_TEST_HTTP=1 explicit opt-in",
                "response": "HTTP 429 with Retry-After: 0",
                "automatic_retries": requests.len() - 1,
                "request_count": requests.len(),
                "cli_exit_code": output.status.code(),
                "cli_stderr": text,
            }))
            .unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn endpoint_overrides_cannot_redirect_the_api_key_to_an_external_host() {
    use std::io::Write as _;
    for endpoint in [
        "https://example.com/search",
        "https://127.0.0.1.evil.example/search",
        "http://localhost/search",
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_faultvet"))
            .args(["diagnose", "--json"])
            .env("EXA_API_KEY", "test-only-key")
            .env("EXA_ENDPOINT", endpoint)
            .env_remove("FAULTVET_TEST_HTTP")
            .env("HTTPS_PROXY", "http://127.0.0.1:9")
            .env("HTTP_PROXY", "http://127.0.0.1:9")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"Error: Cannot find package 'lodash'\n")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success(), "{endpoint}");
        assert!(
            stderr.contains("EXA_ENDPOINT must be a loopback HTTPS URL"),
            "{stderr}"
        );
        assert!(!stderr.contains("test-only-key"), "{stderr}");
    }
}
