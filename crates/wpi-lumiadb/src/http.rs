//! The little HTTP that the downloads need, behind a trait so that the
//! rest of the crate can be tested without a network.
//!
//! [`HttpClient`] is what a client has to do: answer a `HEAD` and a `GET`,
//! the latter with or without a byte range. [`UreqClient`] is the real one.
//! The functions of this module add what every caller wants on top: waiting
//! for `Retry-After`, reading a text, and reading a range into a buffer.

use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::catalog::USER_AGENT;
use crate::{Error, Result};

/// How long a request may take. `None` is no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Limits {
    /// For the whole request, from connecting to the last byte of the body.
    pub whole: Option<Duration>,
    /// For connecting, sending the request and receiving the headers of the
    /// answer, each.
    pub headers: Option<Duration>,
    /// For receiving the body.
    pub body: Option<Duration>,
}

impl Limits {
    /// A limit for the whole request.
    pub const fn whole(limit: Duration) -> Self {
        Limits {
            whole: Some(limit),
            headers: None,
            body: None,
        }
    }

    /// A limit for each step until the headers have arrived, and one for
    /// the body.
    pub const fn steps(headers: Duration, body: Option<Duration>) -> Self {
        Limits {
            whole: None,
            headers: Some(headers),
            body,
        }
    }
}

/// A byte range of a file, both ends included, as the `Range` header has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    /// The first byte.
    pub first: u64,
    /// The last byte.
    pub last: u64,
}

/// The `Content-Range` of an answer to a range request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentRange {
    /// The first byte that is sent.
    pub first: u64,
    /// The last byte that is sent.
    pub last: u64,
    /// The size of the complete file, when the server says it.
    pub complete_length: Option<u64>,
}

impl ContentRange {
    /// Reads a header value like `bytes 0-1023/1852440576`. `None` for
    /// anything else, also for the `bytes */1234` of a refused range.
    pub fn parse(value: &str) -> Option<Self> {
        let rest = value.trim().strip_prefix("bytes")?.trim_start();
        let (range, complete) = rest.split_once('/')?;
        let (first, last) = range.trim().split_once('-')?;
        let first: u64 = first.trim().parse().ok()?;
        let last: u64 = last.trim().parse().ok()?;
        let complete = complete.trim();
        let complete_length = if complete == "*" {
            None
        } else {
            Some(complete.parse().ok()?)
        };
        (first <= last).then_some(ContentRange {
            first,
            last,
            complete_length,
        })
    }
}

/// The answer to a `HEAD` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// The status code.
    pub status: u16,
    /// The `Content-Length`: the size of the file.
    pub content_length: Option<u64>,
    /// Whether `Accept-Ranges` names `bytes`.
    pub accepts_ranges: bool,
    /// The `Retry-After` in seconds, when it has that form.
    pub retry_after: Option<Duration>,
}

/// The answer to a `GET` request. The body has not been read yet.
pub struct Response {
    /// The status code.
    pub status: u16,
    /// The `Content-Length`.
    pub content_length: Option<u64>,
    /// The `Content-Range`, when it is there and readable.
    pub content_range: Option<ContentRange>,
    /// The `Retry-After` in seconds, when it has that form.
    pub retry_after: Option<Duration>,
    /// The body. A body that ends before its `Content-Length` gives an error.
    pub body: Box<dyn Read + Send>,
}

impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("content_length", &self.content_length)
            .field("content_range", &self.content_range)
            .field("retry_after", &self.retry_after)
            .finish_non_exhaustive()
    }
}

/// What a client has to do. Any status code is an answer; only a request
/// that gets no answer at all is an error ([`Error::Unreachable`]).
pub trait HttpClient: Send + Sync {
    /// Sends a `HEAD` request.
    fn head(&self, url: &str, limits: Limits) -> Result<Head>;

    /// Sends a `GET` request, for `range` when one is given.
    fn get(&self, url: &str, range: Option<ByteRange>, limits: Limits) -> Result<Response>;
}

/// The longest `Retry-After` that is waited for. A server that asks for
/// more gets the request counted as failed.
pub const RETRY_AFTER_CAP: Duration = Duration::from_secs(30);

/// How often one request waits for `Retry-After` before the answer is
/// taken as it is.
pub const RETRY_AFTER_WAITS: u32 = 2;

/// Whether the server asks to come back later, and how much later.
///
/// The servers of LumiaDB send `Retry-After` with 429 and 503. The original
/// does not wait for it; the port does, once or twice and not for long,
/// before a request counts as failed.
fn wait_for(status: u16, retry_after: Option<Duration>) -> Option<Duration> {
    matches!(status, 429 | 503)
        .then_some(retry_after?)
        .filter(|wait| *wait <= RETRY_AFTER_CAP)
}

/// Sleeps for `duration`, or less when `cancel` is set. Then fails with
/// [`Error::Cancelled`] when it is set.
pub(crate) fn sleep(duration: Duration, cancel: Option<&AtomicBool>) -> Result<()> {
    let end = Instant::now() + duration;
    loop {
        check(cancel)?;
        let now = Instant::now();
        if now >= end {
            return Ok(());
        }
        std::thread::sleep((end - now).min(Duration::from_millis(50)));
    }
}

/// Fails with [`Error::Cancelled`] when `cancel` is set.
pub(crate) fn check(cancel: Option<&AtomicBool>) -> Result<()> {
    if cancel.is_some_and(|cancel| cancel.load(Ordering::Relaxed)) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

/// Sends a `HEAD` request and waits for `Retry-After` when asked to.
pub fn head(
    client: &dyn HttpClient,
    url: &str,
    limits: Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Head> {
    let mut waits = 0;
    loop {
        check(cancel)?;
        let head = client.head(url, limits)?;
        match wait_for(head.status, head.retry_after) {
            Some(wait) if waits < RETRY_AFTER_WAITS => {
                waits += 1;
                sleep(wait, cancel)?;
            }
            _ => return Ok(head),
        }
    }
}

/// Sends a `GET` request and waits for `Retry-After` when asked to.
pub fn get(
    client: &dyn HttpClient,
    url: &str,
    range: Option<ByteRange>,
    limits: Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Response> {
    let mut waits = 0;
    loop {
        check(cancel)?;
        let response = client.get(url, range, limits)?;
        match wait_for(response.status, response.retry_after) {
            Some(wait) if waits < RETRY_AFTER_WAITS => {
                waits += 1;
                drop(response);
                sleep(wait, cancel)?;
            }
            _ => return Ok(response),
        }
    }
}

/// Whether a status code means success.
pub fn is_success(status: u16) -> bool {
    (200..300).contains(&status)
}

/// The error for an answer that is not success: [`Error::NotFound`] for
/// 401, 403 and 404, which the original takes as "the server does not have
/// the file", [`Error::Status`] otherwise.
pub fn status_error(url: &str, status: u16) -> Error {
    if matches!(status, 401 | 403 | 404) {
        Error::NotFound {
            url: url.to_owned(),
        }
    } else {
        Error::Status {
            url: url.to_owned(),
            status,
        }
    }
}

/// Downloads a text of at most `max_len` bytes. Bytes that are not UTF-8
/// are replaced.
pub fn get_text(
    client: &dyn HttpClient,
    url: &str,
    limits: Limits,
    max_len: u64,
    cancel: Option<&AtomicBool>,
) -> Result<String> {
    let response = get(client, url, None, limits, cancel)?;
    if !is_success(response.status) {
        return Err(status_error(url, response.status));
    }
    let mut bytes = Vec::new();
    response
        .body
        .take(max_len + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| unreachable(url, &error))?;
    if bytes.len() as u64 > max_len {
        return Err(Error::Status {
            url: url.to_owned(),
            status: 413,
        });
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Downloads `buf.len()` bytes from `first` on into `buf`, in one request.
/// Anything but exactly that range is refused.
pub fn get_range_into(
    client: &dyn HttpClient,
    url: &str,
    first: u64,
    buf: &mut [u8],
    limits: Limits,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    if buf.is_empty() {
        return Ok(());
    }
    let range = ByteRange {
        first,
        last: first + buf.len() as u64 - 1,
    };
    let mut response = get(client, url, Some(range), limits, cancel)?;
    check_range(url, &response, first, None)?;
    response
        .body
        .read_exact(buf)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::UnexpectedEof => Error::CutOff,
            _ => unreachable(url, &error),
        })
}

/// Checks that an answer to a range request is that range: status 206, the
/// first byte where it was asked for, and the size of the file as expected
/// when `size` is given and the server says it.
pub fn check_range(url: &str, response: &Response, first: u64, size: Option<u64>) -> Result<()> {
    if matches!(response.status, 401 | 403 | 404) {
        return Err(status_error(url, response.status));
    }
    let fits = response.status == 206
        && response.content_range.is_some_and(|range| {
            range.first == first
                && match (size, range.complete_length) {
                    (Some(size), Some(complete)) => size == complete,
                    _ => true,
                }
        });
    if fits {
        Ok(())
    } else {
        Err(Error::WrongRange {
            status: response.status,
        })
    }
}

pub(crate) fn unreachable(url: &str, error: &dyn std::fmt::Display) -> Error {
    Error::Unreachable {
        url: url.to_owned(),
        message: error.to_string(),
    }
}

/// The real client, with `ureq`: blocking, TLS by rustls with the
/// certificates that the system trusts. The proxy is taken from the usual
/// environment variables, else from the settings of the system. Every request carries
/// [`USER_AGENT`].
#[derive(Debug, Clone)]
pub struct UreqClient {
    agent: ureq::Agent,
    proxies: Arc<Mutex<Proxies>>,
}

impl Default for UreqClient {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqClient {
    /// A client with its own pool of connections.
    pub fn new() -> Self {
        // rustls marks its ring provider deprecated because ring has no
        // post-quantum key exchange. The other provider, aws-lc-rs, needs
        // CMake and more of a C toolchain to build on every system; public
        // firmware files do not need post-quantum secrecy.
        #[allow(deprecated)]
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .tls_config(tls)
            .build();
        UreqClient {
            agent: ureq::Agent::new_with_config(config),
            proxies: Arc::default(),
        }
    }

    /// The proxy for an address: the one of the environment variables, else
    /// the one of the system settings. The own computer needs none.
    fn proxy(&self, url: &str) -> Option<ureq::Proxy> {
        if let Some(proxy) = ureq::Proxy::try_from_env() {
            return Some(proxy);
        }
        let uri: ureq::http::Uri = url.parse().ok()?;
        if matches!(uri.host()?, "localhost" | "127.0.0.1" | "[::1]") {
            return None;
        }
        let origin = format!("{}://{}/", uri.scheme_str()?, uri.authority()?);
        let mut proxies = self.proxies.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((asked, proxy)) = proxies.get(&origin)
            && asked.elapsed() < PROXY_KEPT
        {
            return proxy.clone();
        }
        let proxy = system_proxy(&origin);
        proxies.insert(origin, (Instant::now(), proxy.clone()));
        proxy
    }
}

/// How long the answer of the system about a proxy is used again: a download
/// makes many requests, and a PAC script can take a while.
const PROXY_KEPT: Duration = Duration::from_secs(60);

/// How long the system may take to find the proxy.
const PROXY_LIMIT: Duration = Duration::from_secs(10);

/// The proxies that the system gave, by the scheme and host they are for.
type Proxies = HashMap<String, (Instant, Option<ureq::Proxy>)>;

/// Asks the system for the proxy of an address, `None` for a direct
/// connection. A PAC script that fails means a direct connection too, as in
/// the browsers.
fn system_proxy(origin: &str) -> Option<ureq::Proxy> {
    let mut resolver = proxyres::resolver::Resolver::new();
    resolver.get_proxies_for_url(origin).ok()?;
    resolver.wait(Some(PROXY_LIMIT));
    first_proxy(&resolver.proxies())
}

/// The first entry of a list of proxies that can be used.
// shortcut: the entries after it are not tried when it does not answer, do
// that when a network relies on it.
fn first_proxy(list: &[&str]) -> Option<ureq::Proxy> {
    list.iter()
        .find_map(|entry| match *entry {
            "direct://" => Some(None),
            entry => ureq::Proxy::new(entry).ok().map(Some),
        })
        .flatten()
}

fn header<'a>(headers: &'a ureq::http::HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn number(headers: &ureq::http::HeaderMap, name: &str) -> Option<u64> {
    header(headers, name).and_then(|value| value.trim().parse().ok())
}

fn retry_after(headers: &ureq::http::HeaderMap) -> Option<Duration> {
    number(headers, "retry-after").map(Duration::from_secs)
}

fn with_limits<B>(
    request: ureq::RequestBuilder<B>,
    limits: Limits,
    proxy: Option<ureq::Proxy>,
) -> ureq::RequestBuilder<B> {
    request
        .config()
        .proxy(proxy)
        .timeout_global(limits.whole)
        .timeout_connect(limits.headers)
        .timeout_send_request(limits.headers)
        .timeout_recv_response(limits.headers)
        .timeout_recv_body(limits.body)
        .build()
}

impl HttpClient for UreqClient {
    fn head(&self, url: &str, limits: Limits) -> Result<Head> {
        let response = with_limits(self.agent.head(url), limits, self.proxy(url))
            .call()
            .map_err(|error| unreachable(url, &error))?;
        let headers = response.headers();
        Ok(Head {
            status: response.status().as_u16(),
            content_length: number(headers, "content-length"),
            accepts_ranges: header(headers, "accept-ranges").is_some_and(|value| {
                value
                    .split(',')
                    .any(|unit| unit.trim().eq_ignore_ascii_case("bytes"))
            }),
            retry_after: retry_after(headers),
        })
    }

    fn get(&self, url: &str, range: Option<ByteRange>, limits: Limits) -> Result<Response> {
        let mut request = self.agent.get(url);
        if let Some(range) = range {
            request = request.header("Range", format!("bytes={}-{}", range.first, range.last));
        }
        let response = with_limits(request, limits, self.proxy(url))
            .call()
            .map_err(|error| unreachable(url, &error))?;
        let headers = response.headers();
        let status = response.status().as_u16();
        let content_length = number(headers, "content-length");
        let content_range = header(headers, "content-range").and_then(ContentRange::parse);
        let retry_after = retry_after(headers);
        Ok(Response {
            status,
            content_length,
            content_range,
            retry_after,
            body: Box::new(response.into_body().into_reader()),
        })
    }
}

/// The most of an answer of the shared profile service that is read: far
/// more than a list of profiles needs.
const SERVICE_ANSWER_LIMIT: u64 = 1 << 20;

/// The requests of the shared profile service of `wpi-repo`: a short
/// lookup and a short report, each with the limit of time the request
/// names. Redirects are not followed, and every answer is given back
/// whatever its status.
impl wpi_repo::shared::HttpExchange for UreqClient {
    fn exchange(
        &self,
        request: &wpi_repo::shared::HttpRequest,
    ) -> std::result::Result<wpi_repo::shared::HttpResponse, String> {
        let answer = match (request.method, &request.body) {
            ("GET", None) => {
                let mut call = self.agent.get(&request.url);
                for (name, value) in &request.headers {
                    call = call.header(*name, value);
                }
                call.config()
                    .proxy(self.proxy(&request.url))
                    .timeout_global(Some(request.timeout))
                    .max_redirects(0)
                    .build()
                    .call()
            }
            ("POST", Some(body)) => {
                let mut call = self.agent.post(&request.url);
                for (name, value) in &request.headers {
                    call = call.header(*name, value);
                }
                call.config()
                    .proxy(self.proxy(&request.url))
                    .timeout_global(Some(request.timeout))
                    .max_redirects(0)
                    .build()
                    .send(&body[..])
            }
            (method, _) => return Err(format!("a {method} request of this kind is not sent")),
        };
        let mut answer = answer.map_err(|error| error.to_string())?;
        let status = answer.status().as_u16();
        let body = answer
            .body_mut()
            .with_config()
            .limit(SERVICE_ANSWER_LIMIT)
            .read_to_vec()
            .map_err(|error| error.to_string())?;
        Ok(wpi_repo::shared::HttpResponse { status, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_usable_proxy() {
        let uri = |list: &[&str]| first_proxy(list).map(|proxy| (proxy.protocol(), proxy.port()));
        assert_eq!(
            uri(&["http://a.example:8080", "direct://"]),
            Some((ureq::ProxyProtocol::Http, 8080))
        );
        assert_eq!(
            uri(&["ftp://a.example:21", "socks://b.example:1080"]),
            Some((ureq::ProxyProtocol::Socks5, 1080))
        );
        assert_eq!(uri(&["direct://", "http://a.example:8080"]), None);
        assert_eq!(uri(&[]), None);
    }

    #[test]
    fn content_ranges() {
        assert_eq!(
            ContentRange::parse("bytes 0-1023/1852440576"),
            Some(ContentRange {
                first: 0,
                last: 1023,
                complete_length: Some(1_852_440_576)
            })
        );
        assert_eq!(
            ContentRange::parse(" bytes 5-9/*"),
            Some(ContentRange {
                first: 5,
                last: 9,
                complete_length: None
            })
        );
        for bad in [
            "bytes */100",
            "bytes 9-5/100",
            "items 0-1/2",
            "bytes 0-1",
            "",
            "bytes a-1/2",
        ] {
            assert_eq!(ContentRange::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn retry_after_is_waited_for_within_the_cap() {
        let s = |secs| Some(Duration::from_secs(secs));
        assert_eq!(wait_for(503, s(3)), s(3));
        assert_eq!(wait_for(429, s(30)), s(30));
        assert_eq!(wait_for(503, s(31)), None);
        assert_eq!(wait_for(503, None), None);
        assert_eq!(wait_for(500, s(1)), None);
        assert_eq!(wait_for(200, s(1)), None);
    }

    #[test]
    fn not_found_statuses() {
        for status in [401, 403, 404] {
            assert!(status_error("u", status).is_not_found());
        }
        assert!(matches!(
            status_error("u", 500),
            Error::Status { status: 500, .. }
        ));
    }
}
