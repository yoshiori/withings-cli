//! A one-shot HTTP listener for the OAuth redirect: just enough HTTP/1.1 to
//! read one request line and answer with a plain-text page.

use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use crate::error::CliError;

/// The most a request head may take; the redirect is a few hundred bytes.
pub const MAX_REQUEST_BYTES: usize = 8 * 1024;
/// How long one connection may take to send its request head.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const LOOPBACK_HOSTS: [&str; 2] = ["localhost", "127.0.0.1"];
const DEFAULT_HTTP_PORT: u16 = 80;

/// Listens on `127.0.0.1:port` only: the redirect carries the authorization
/// code, which must not be reachable from other machines.
pub async fn bind_loopback(port: u16) -> Result<TcpListener, CliError> {
    TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| {
        CliError::other(format!(
            "could not listen on 127.0.0.1:{port} ({e}); stop whatever uses the port, \
             pass --port, or run `withings login --manual`"
        ))
    })
}

/// The port and path of a loopback redirect URI such as
/// `http://localhost:8765/callback`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopbackRedirect {
    pub port: u16,
    pub path: String,
}

/// Parses the redirect URI the listener has to serve. Only `http` URIs on
/// `localhost` or `127.0.0.1` can be served; anything else needs `--manual`.
pub fn parse_loopback_redirect(uri: &str) -> Result<LoopbackRedirect, CliError> {
    let unusable = |why: &str| {
        CliError::other(format!(
            "the redirect URI {uri:?} {why}, so `withings login` cannot receive the redirect \
             itself; register and configure a redirect URI such as \
             http://localhost:8765/callback, or run `withings login --manual`"
        ))
    };
    let rest = uri
        .strip_prefix("http://")
        .ok_or_else(|| unusable("does not start with http://"))?;
    if rest.contains('#') {
        return Err(unusable("has a fragment"));
    }
    let split = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, path_and_query) = rest.split_at(split);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (
            host,
            port.parse::<u16>()
                .ok()
                .filter(|p| *p != 0)
                .ok_or_else(|| unusable("has an invalid port"))?,
        ),
        None => (authority, DEFAULT_HTTP_PORT),
    };
    if !LOOPBACK_HOSTS.contains(&host) {
        return Err(unusable("is not on localhost or 127.0.0.1"));
    }
    let path = path_and_query
        .split('?')
        .next()
        .filter(|p| !p.is_empty())
        .unwrap_or("/");
    Ok(LoopbackRedirect {
        port,
        path: path.to_owned(),
    })
}

/// What a request asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// `GET <callback path>?<query>`; `query` is empty without `?`.
    Callback { query: String },
    /// A GET for another path, such as `/favicon.ico`.
    OtherPath,
}

/// Why a request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadRequest {
    Malformed,
    MethodNotAllowed,
    TooLarge,
}

impl BadRequest {
    fn status(self) -> &'static str {
        match self {
            Self::Malformed => "400 Bad Request",
            Self::MethodNotAllowed => "405 Method Not Allowed",
            Self::TooLarge => "431 Request Header Fields Too Large",
        }
    }
}

/// Parses the request line of `head` (the bytes received so far). The
/// target must be in origin form (`/path?query`).
pub fn parse_request(head: &[u8], callback_path: &str) -> Result<Request, BadRequest> {
    let line_end =
        head.windows(2)
            .position(|w| w == b"\r\n")
            .ok_or(if head.len() >= MAX_REQUEST_BYTES {
                BadRequest::TooLarge
            } else {
                BadRequest::Malformed
            })?;
    let line = std::str::from_utf8(&head[..line_end]).map_err(|_| BadRequest::Malformed)?;
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(BadRequest::Malformed);
    };
    if !version.starts_with("HTTP/1.") || !target.starts_with('/') {
        return Err(BadRequest::Malformed);
    }
    if method != "GET" {
        return Err(BadRequest::MethodNotAllowed);
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path == callback_path {
        Ok(Request::Callback {
            query: query.to_owned(),
        })
    } else {
        Ok(Request::OtherPath)
    }
}

/// Reads a request head: up to the blank line, at most
/// [`MAX_REQUEST_BYTES`].
async fn read_head(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while head.len() < MAX_REQUEST_BYTES && !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        head.extend_from_slice(&buf[..n]);
    }
    Ok(head)
}

pub async fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    // The browser may already be gone; the terminal has the outcome anyway.
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// Accepts connections until one requests `callback_path`, answering the
/// others with an error page. Returns that connection, still unanswered, and
/// the request's query. Gives up after `timeout`.
pub async fn wait_for_callback(
    listener: &TcpListener,
    callback_path: &str,
    timeout: Duration,
) -> Result<(TcpStream, String), CliError> {
    let wait = async {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                continue;
            };
            let head = match tokio::time::timeout(READ_TIMEOUT, read_head(&mut stream)).await {
                Ok(Ok(head)) => head,
                _ => continue,
            };
            match parse_request(&head, callback_path) {
                Ok(Request::Callback { query }) => return (stream, query),
                Ok(Request::OtherPath) => {
                    respond(
                        &mut stream,
                        "404 Not Found",
                        "Not found. This server only receives the Withings login redirect.\n",
                    )
                    .await;
                }
                Err(bad) => respond(&mut stream, bad.status(), "Bad request.\n").await,
            }
        }
    };
    tokio::time::timeout(timeout, wait).await.map_err(|_| {
        CliError::other(format!(
            "no login redirect arrived within {} seconds; run `withings login` again (with a \
             longer --timeout), or use `withings login --manual`",
            timeout.as_secs()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_redirects_give_port_and_path() {
        let ok = |uri: &str| parse_loopback_redirect(uri).unwrap();
        assert_eq!(
            ok("http://localhost:8765/callback"),
            LoopbackRedirect {
                port: 8765,
                path: "/callback".into()
            }
        );
        assert_eq!(
            ok("http://127.0.0.1:9000/a/b?x=1"),
            LoopbackRedirect {
                port: 9000,
                path: "/a/b".into()
            }
        );
        assert_eq!(
            ok("http://localhost"),
            LoopbackRedirect {
                port: 80,
                path: "/".into()
            }
        );
        assert_eq!(ok("http://localhost:1?x").path, "/");
    }

    #[test]
    fn non_loopback_redirects_point_to_manual() {
        for bad in [
            "https://localhost:8765/callback",
            "http://example.com/callback",
            "http://localhost.example.com:80/cb",
            "http://localhost:0/cb",
            "http://localhost:99999/cb",
            "http://localhost:x/cb",
            "http://user@localhost:1/cb",
            "http://localhost:1/cb#frag",
            "localhost:8765/callback",
        ] {
            let err = parse_loopback_redirect(bad).unwrap_err().to_string();
            assert!(err.contains("--manual"), "{bad}: {err}");
        }
    }

    #[test]
    fn request_to_the_callback_path_gives_the_query() {
        let head = b"GET /callback?code=abc&state=xyz HTTP/1.1\r\nHost: localhost\r\n\r\n";
        assert_eq!(
            parse_request(head, "/callback"),
            Ok(Request::Callback {
                query: "code=abc&state=xyz".into()
            })
        );
        assert_eq!(
            parse_request(b"GET /callback HTTP/1.0\r\n\r\n", "/callback"),
            Ok(Request::Callback { query: "".into() })
        );
    }

    #[test]
    fn request_to_another_path_is_not_the_callback() {
        for head in [
            &b"GET /favicon.ico HTTP/1.1\r\n\r\n"[..],
            b"GET /callback/extra?code=1 HTTP/1.1\r\n\r\n",
            b"GET /callbackx?code=1 HTTP/1.1\r\n\r\n",
            b"GET /?code=1 HTTP/1.1\r\n\r\n",
        ] {
            assert_eq!(parse_request(head, "/callback"), Ok(Request::OtherPath));
        }
    }

    #[test]
    fn malformed_requests_are_refused() {
        for head in [
            &b""[..],
            b"GET /callback HTTP/1.1",
            b"\r\n",
            b"GET /callback\r\n\r\n",
            b"GET  /callback HTTP/1.1\r\n\r\n",
            b"GET /callback HTTP/1.1 extra\r\n\r\n",
            b"GET http://evil/callback HTTP/1.1\r\n\r\n",
            b"GET /callback SPDY/3\r\n\r\n",
            b"GET /call\xffback HTTP/1.1\r\n\r\n",
        ] {
            assert_eq!(
                parse_request(head, "/callback"),
                Err(BadRequest::Malformed),
                "{:?}",
                String::from_utf8_lossy(head)
            );
        }
        assert_eq!(
            parse_request(b"POST /callback HTTP/1.1\r\n\r\n", "/callback"),
            Err(BadRequest::MethodNotAllowed)
        );
    }

    #[test]
    fn oversized_requests_are_refused() {
        let mut head = b"GET /callback?code=".to_vec();
        head.resize(MAX_REQUEST_BYTES, b'a');
        assert_eq!(parse_request(&head, "/callback"), Err(BadRequest::TooLarge));
    }

    #[tokio::test]
    async fn listener_skips_other_requests_and_returns_the_callback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client = tokio::spawn(async move {
            let mut statuses = Vec::new();
            for request in [
                "GET /favicon.ico HTTP/1.1\r\n\r\n".to_owned(),
                // Exactly the limit, so the server has read everything when it
                // closes (unread data would make the close a reset).
                format!("GET /cb?{}", "a".repeat(MAX_REQUEST_BYTES - 8)),
                "BREW /cb HTTP/1.1\r\n\r\n".to_owned(),
                "GET /cb?code=c&state=s HTTP/1.1\r\n\r\n".to_owned(),
            ] {
                let mut stream = TcpStream::connect(addr).await.unwrap();
                stream.write_all(request.as_bytes()).await.unwrap();
                let mut response = String::new();
                let _ = stream.read_to_string(&mut response).await;
                statuses.push(response.lines().next().unwrap_or("").to_owned());
            }
            statuses
        });
        let (mut stream, query) = wait_for_callback(&listener, "/cb", Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(query, "code=c&state=s");
        respond(&mut stream, "200 OK", "done\n").await;
        drop(stream);
        let statuses = tokio::time::timeout(Duration::from_secs(10), client)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            statuses,
            [
                "HTTP/1.1 404 Not Found",
                "HTTP/1.1 431 Request Header Fields Too Large",
                "HTTP/1.1 405 Method Not Allowed",
                "HTTP/1.1 200 OK",
            ]
        );
    }

    #[tokio::test]
    async fn listener_binds_to_loopback_only() {
        let listener = bind_loopback(0).await.unwrap();
        assert!(listener.local_addr().unwrap().ip().is_loopback());
    }

    #[tokio::test]
    async fn listener_gives_up_after_the_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let err = wait_for_callback(&listener, "/cb", Duration::from_millis(50))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("no login redirect arrived"), "{err}");
    }
}
