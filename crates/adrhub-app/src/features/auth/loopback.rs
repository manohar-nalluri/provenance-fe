//! One-shot HTTP listener on 127.0.0.1 that receives Google's redirect.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};

use url::Url;

pub struct Loopback {
    listener: TcpListener,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Redirect {
    Code { code: String, state: String },
    Denied(String),
}

impl Loopback {
    pub fn bind() -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        Ok(Self { listener })
    }

    pub fn redirect_uri(&self) -> String {
        let port = self.listener.local_addr().map(|a| a.port()).unwrap_or(0);
        format!("http://127.0.0.1:{port}")
    }

    /// Wait for the redirect, ignoring unrelated requests such as favicons.
    pub fn wait(&self, timeout: Duration) -> std::io::Result<Redirect> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(r) = handle(stream) {
                        return Ok(r);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(std::io::ErrorKind::TimedOut.into());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(e),
            }
        }
    }
}

fn handle(mut stream: TcpStream) -> Option<Redirect> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf).ok()?;
    let request = String::from_utf8_lossy(&buf[..n]);
    let target = request.lines().next()?.split_whitespace().nth(1)?;
    let url = Url::parse("http://127.0.0.1").ok()?.join(target).ok()?;
    let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();

    let redirect = if let Some(err) = params.get("error") {
        Redirect::Denied(err.clone())
    } else if let (Some(code), Some(state)) = (params.get("code"), params.get("state")) {
        Redirect::Code { code: code.clone(), state: state.clone() }
    } else {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return None;
    };
    let body = "<html><body style=\"font-family:-apple-system\"><h3>You can close this tab and return to Provenance.</h3></body></html>";
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    Some(redirect)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(uri: &str, path: &str) {
        let addr = uri.trim_start_matches("http://");
        let mut s = TcpStream::connect(addr).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
    }

    #[test]
    fn wait_should_return_code_and_state_after_ignoring_favicon() {
        let lb = Loopback::bind().unwrap();
        let uri = lb.redirect_uri();
        let t = std::thread::spawn(move || {
            get(&uri, "/favicon.ico");
            get(&uri, "/?code=abc&state=xyz");
        });
        let r = lb.wait(Duration::from_secs(5)).unwrap();
        t.join().unwrap();
        assert_eq!(r, Redirect::Code { code: "abc".into(), state: "xyz".into() });
    }

    #[test]
    fn wait_should_report_denied_consent() {
        let lb = Loopback::bind().unwrap();
        let uri = lb.redirect_uri();
        let t = std::thread::spawn(move || get(&uri, "/?error=access_denied"));
        let r = lb.wait(Duration::from_secs(5)).unwrap();
        t.join().unwrap();
        assert_eq!(r, Redirect::Denied("access_denied".into()));
    }

    #[test]
    fn wait_should_time_out() {
        let lb = Loopback::bind().unwrap();
        let e = lb.wait(Duration::from_millis(100)).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
    }
}
