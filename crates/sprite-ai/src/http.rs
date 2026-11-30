//! A very thin layer over HTTPS: send, wait no longer than said, read, download.
//!
//! [`Online`] is the one the program runs with, over `ureq`. Everything above it talks to a [`Wire`], two methods,
//! so that the tests answer from a script with nothing sent anywhere. The key goes into the request's header and
//! nowhere else: not into a log, not into a file, not into what comes back when the service refuses. A picture is
//! downloaded from the address the service gives with no key at all, as that is another party's address.

use std::time::Duration;

use anyhow::{Context as _, Result, bail};

/// How much of an answer is read at most: a picture comes back in base64, some tens of MB at the largest.
pub const LARGEST: u64 = 256 * 1024 * 1024;

/// The headers a service marks a request by, to say to its support.
const MARKS: [&str; 4] = ["x-tt-logid", "x-request-id", "request-id", "x-trace-id"];

/// What a service answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
    /// The service's mark of the request, from its headers.
    pub request_id: Option<String>,
}

/// Why nothing came back at all: the service was not reached, or did not answer in time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unreached {
    /// It was reached and said nothing in time; else it could not be reached.
    pub timed_out: bool,
    pub message: String,
}

impl Unreached {
    /// The network's fault, whatever it was.
    pub fn network(message: impl Into<String>) -> Self {
        Self {
            timed_out: false,
            message: message.into(),
        }
    }

    /// Nothing came in time.
    pub fn late(message: impl Into<String>) -> Self {
        Self {
            timed_out: true,
            message: message.into(),
        }
    }
}

/// The two things asked of the network.
pub trait Wire: Send + Sync {
    /// `body` to `url` with the key, and no longer than `timeout` for the whole of it.
    fn post(&self, url: &str, key: &str, body: &[u8], timeout: Duration) -> std::result::Result<Answer, Unreached>;

    /// What is at `url`, with no key: another party's address, signed into itself.
    fn get(&self, url: &str, timeout: Duration) -> std::result::Result<Vec<u8>, Unreached>;
}

/// The network as it is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Online;

impl Online {
    /// An agent that waits no longer than `timeout` for the whole of a request, and takes any status as an
    /// answer and not as a failure.
    fn agent(timeout: Duration) -> ureq::Agent {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .build()
            .into()
    }
}

impl Wire for Online {
    fn post(&self, url: &str, key: &str, body: &[u8], timeout: Duration) -> std::result::Result<Answer, Unreached> {
        // The key is put into the header and dropped with the request: nothing else holds it.
        let mut response = Self::agent(timeout)
            .post(url)
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .send(body)
            .map_err(unreached)?;
        let status = response.status().as_u16();
        let request_id = MARKS.iter().find_map(|mark| {
            response
                .headers()
                .get(*mark)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        });
        let body = response
            .body_mut()
            .with_config()
            .limit(LARGEST)
            .read_to_vec()
            .map_err(unreached)?;
        Ok(Answer {
            status,
            body,
            request_id,
        })
    }

    fn get(&self, url: &str, timeout: Duration) -> std::result::Result<Vec<u8>, Unreached> {
        let mut response = Self::agent(timeout).get(url).call().map_err(unreached)?;
        let status = response.status().as_u16();
        // A redirect is followed to where the picture is; an address that answers anything but well was not the
        // picture's, and that is said of here rather than left to whoever decodes it.
        if !(200..300).contains(&status) {
            return Err(Unreached::network(format!("the picture was not there: {status}")));
        }
        response
            .body_mut()
            .with_config()
            .limit(LARGEST)
            .read_to_vec()
            .map_err(unreached)
    }
}

/// Why ureq could not answer, in a line. The line is built from the error alone, and the error alone has no key
/// in it: ureq's errors say the address, the status or the socket, and not what was sent.
fn unreached(error: ureq::Error) -> Unreached {
    use ureq::Error;
    match &error {
        Error::Timeout(_) => Unreached::late(format!("nothing came in time: {error}")),
        Error::Io(inner) if inner.kind() == std::io::ErrorKind::TimedOut => {
            Unreached::late(format!("nothing came in time: {error}"))
        }
        _ => Unreached::network(format!("{error}")),
    }
}

/// Whether `url` is one a key may be sent to: HTTPS, or plain HTTP to this machine alone, as the tests have it.
pub fn takes_a_key(url: &str) -> Result<()> {
    let (scheme, rest) = url
        .split_once("://")
        .with_context(|| format!("the address {url:?} says no scheme"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let local = ["127.0.0.1", "localhost", "[::1]"]
        .iter()
        .any(|this| host == *this || host.strip_prefix(this).is_some_and(|rest| rest.starts_with(':')));
    match scheme {
        "https" => Ok(()),
        "http" if local => Ok(()),
        "http" => bail!("a key is not sent over plain HTTP to {host}"),
        other => bail!("the address is {other:?}, and not one a request can be sent to"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Answer, Unreached, takes_a_key};

    #[test]
    fn a_key_goes_over_https_or_to_this_machine_alone() {
        assert!(takes_a_key("https://ark.cn-beijing.volces.com/api/v3/images/generations").is_ok());
        assert!(takes_a_key("http://127.0.0.1:8080/images/generations").is_ok());
        assert!(takes_a_key("http://[::1]:8080/x").is_ok());
        assert!(
            takes_a_key("http://example.com/v1/images").is_err(),
            "not over the open network"
        );
        assert!(takes_a_key("ftp://example.com/x").is_err());
        assert!(takes_a_key("example.com/no-scheme").is_err());
    }

    #[test]
    fn why_nothing_came_is_said_two_ways() {
        assert!(Unreached::late("nothing came in time").timed_out);
        assert!(!Unreached::network("connection refused").timed_out);
        assert_eq!(
            Answer {
                status: 200,
                body: vec![1, 2],
                request_id: Some("log-1".to_owned()),
            }
            .request_id
            .as_deref(),
            Some("log-1")
        );
    }
}
