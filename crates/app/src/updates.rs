//! Extras > Check for Updates: asks GitHub which release is the latest.
//! The only network access in the program, made only when the user picks
//! that command; nothing is downloaded, and nothing but the program's name
//! is sent.
//!
//! GitHub answers `releases/latest` with a redirect to the release's page,
//! whose address ends in its tag. Reading the tag from there needs no JSON
//! and is free of the API's hourly limit per address, which a shared
//! connection can use up.

use std::ffi::c_void;
use std::fmt;

use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_COOKIES, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_QUERY_LOCATION, WinHttpCloseHandle,
    WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::core::{Error, PCWSTR, Result, w};

/// The page the user is offered. Always this address, never one read from
/// the answer.
pub const RELEASES: &str = "https://github.com/Ikkoru/paintSimple/releases";

/// How long looking up the server, connecting, sending and waiting for the
/// answer may each take.
const TIMEOUT_MS: i32 = 5000;

/// A release's number, `0.1.2`; compares as numbers, so 0.10 is past 0.9.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    /// This program's.
    pub fn own() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("the package's version is three numbers")
    }

    fn parse(s: &str) -> Option<Self> {
        let mut parts = s.split('.').map(|p| p.parse().ok());
        let v = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(Self(v))
    }

    /// The version in a release page's address: `.../releases/tag/v0.1.2`.
    fn in_address(address: &str) -> Option<Self> {
        let (_, tag) = address.rsplit_once("/releases/tag/")?;
        Self::parse(tag.strip_prefix('v')?)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.0;
        write!(f, "{a}.{b}.{c}")
    }
}

/// A WinHTTP handle, closed when dropped.
struct Handle(*mut c_void);

impl Handle {
    /// What a WinHTTP function returned; null is a failure.
    fn new(h: *mut c_void) -> Result<Self> {
        if h.is_null() { Err(Error::from_thread()) } else { Ok(Self(h)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle WinHTTP returned, closed once.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// The latest release's version; `None` when GitHub cannot be reached or
/// its answer holds none. Blocks: call it on a worker. For tests, `port`
/// asks an HTTP server on this PC instead.
pub fn latest(port: Option<u16>) -> Option<Version> {
    Version::in_address(&latest_address(port).ok()?)
}

/// Where `releases/latest` redirects to.
fn latest_address(port: Option<u16>) -> Result<String> {
    let (server, number, flags) = match port {
        None => (w!("github.com"), 443, WINHTTP_FLAG_SECURE),
        Some(p) => (w!("127.0.0.1"), p, WINHTTP_OPEN_REQUEST_FLAGS(0)),
    };
    // SAFETY: the strings are static, the handles live to the end of the
    // block in the order WinHTTP wants them closed, and each buffer is a
    // local passed with its size.
    unsafe {
        let agent = w!("paintSimple");
        let session =
            Handle::new(WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS)?;
        let server = Handle::new(WinHttpConnect(session.0, server, number, 0))?;
        let path = w!("/Ikkoru/paintSimple/releases/latest");
        let request = Handle::new(WinHttpOpenRequest(
            server.0,
            w!("HEAD"),
            path,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ))?;
        let off = WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES;
        WinHttpSetOption(Some(request.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&off.to_ne_bytes()))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
        let mut buf = [0u16; 1024];
        let mut bytes = size_of_val(&buf) as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_LOCATION,
            PCWSTR::null(),
            Some(buf.as_mut_ptr().cast()),
            &mut bytes,
            std::ptr::null_mut(),
        )?;
        Ok(String::from_utf16_lossy(&buf[..bytes as usize / 2]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_from_the_address_and_compare_as_numbers() {
        let at = |tag: &str| Version::in_address(&format!("{RELEASES}/tag/{tag}"));
        assert_eq!(at("v0.1.2"), Some(Version([0, 1, 2])));
        assert!(at("v0.10.0") > at("v0.9.9") && at("v1.0.0") > at("v0.99.0"));
        for no in ["0.1.2", "v0.1", "v0.1.2.3", "v0.1.2-beta", "v0.1.x", "v", "", "v0.1.99999999999"] {
            assert_eq!(at(no), None, "{no}");
        }
        // What GitHub redirects to while there is no release.
        assert_eq!(Version::in_address(RELEASES), None);
        assert_eq!(Version::own().to_string(), env!("CARGO_PKG_VERSION"));
    }
}
