//! Header copying rules for the edge.
//!
//! Hop-by-hop headers and every header a `Connection` value names are removed. `Host` is kept,
//! `Content-Length` is kept, `Transfer-Encoding` is dropped so the HTTP/1.1 engines choose framing,
//! and the peer address is appended to the existing `X-Forwarded-For` chain without replacing it.

use std::net::IpAddr;

use http::HeaderMap;
use http::header::{
    CONNECTION, CONTENT_LENGTH, EXPECT, HOST, TE, TRAILER, TRANSFER_ENCODING, UPGRADE,
};
use http::header::{HeaderName, HeaderValue};

const X_FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");

fn is_hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-connection"
            | "transfer-encoding"
            | "te"
            | "trailer"
            | "upgrade"
            | "proxy-authenticate"
            | "proxy-authorization"
    )
}

/// Collects every header name listed by any `Connection` value. Invalid names are ignored because
/// they cannot name a forwarded header.
pub fn connection_tokens(headers: &HeaderMap) -> Vec<HeaderName> {
    let mut tokens = Vec::new();
    for value in headers.get_all(CONNECTION).iter() {
        let Ok(value) = value.to_str() else {
            continue;
        };
        for token in value.split(',') {
            let token = token.trim();
            if token.is_empty() {
                continue;
            }
            if let Ok(name) = HeaderName::from_bytes(token.as_bytes())
                && !tokens.contains(&name)
            {
                tokens.push(name);
            }
        }
    }
    tokens
}

fn strip_named(name: &HeaderName, tokens: &[HeaderName]) -> bool {
    tokens.contains(name)
}

/// Appends the TCP peer to the existing `X-Forwarded-For` chain.
fn append_forwarded_for(headers: &mut HeaderMap, existing: Vec<HeaderValue>, peer: IpAddr) {
    let peer = peer.to_string();
    let Ok(peer_value) = HeaderValue::from_str(&peer) else {
        return;
    };
    if existing.is_empty() {
        headers.append(X_FORWARDED_FOR, peer_value);
        return;
    }

    let mut values = existing;
    let last = match values.pop() {
        Some(last) => last,
        None => {
            headers.append(X_FORWARDED_FOR, peer_value);
            return;
        }
    };
    for value in values {
        headers.append(X_FORWARDED_FOR, value);
    }

    let mut combined = Vec::with_capacity(last.as_bytes().len() + 2 + peer.len());
    combined.extend_from_slice(last.as_bytes());
    combined.extend_from_slice(b", ");
    combined.extend_from_slice(peer.as_bytes());
    match HeaderValue::from_bytes(&combined) {
        Ok(value) => {
            headers.append(X_FORWARDED_FOR, value);
        }
        Err(_) => {
            headers.append(X_FORWARDED_FOR, last);
            headers.append(X_FORWARDED_FOR, peer_value);
        }
    }
}

/// Copies end-to-end request headers in place. `Host` survives; the configured client-IP header
/// passes through untouched; `Expect` is dropped because the edge's own server answers
/// `100-continue` before the body is polled.
pub fn filter_request_headers(headers: &mut HeaderMap, peer: IpAddr, upstream_authority: &str) {
    let tokens = connection_tokens(headers);
    let old = std::mem::take(headers);
    let mut current: Option<HeaderName> = None;
    let mut host_seen = false;
    let mut forwarded = Vec::new();

    for (name, value) in old {
        if let Some(name) = name {
            current = Some(name);
        }
        let Some(name) = current.as_ref() else {
            continue;
        };
        if is_hop_by_hop(name)
            || strip_named(name, &tokens)
            || *name == EXPECT
            || *name == CONNECTION
        {
            continue;
        }
        if *name == X_FORWARDED_FOR {
            forwarded.push(value);
            continue;
        }
        if *name == HOST {
            host_seen = true;
        }
        headers.append(name, value);
    }

    if !host_seen && let Ok(value) = HeaderValue::from_str(upstream_authority) {
        headers.append(HOST, value);
    }
    append_forwarded_for(headers, forwarded, peer);
}

/// Copies the end-to-end headers of an upgrade request for the dedicated upstream connection.
/// `Connection` is replaced with exactly `Upgrade`; the `Upgrade` value and `Sec-WebSocket-*`
/// headers survive; body framing is dropped because the tunnel carries bytes after the handshake.
pub fn filter_upgrade_request_headers(
    headers: &mut HeaderMap,
    peer: IpAddr,
    upstream_authority: &str,
) {
    let tokens = connection_tokens(headers);
    let old = std::mem::take(headers);
    let mut current: Option<HeaderName> = None;
    let mut host_seen = false;
    let mut forwarded = Vec::new();

    for (name, value) in old {
        if let Some(name) = name {
            current = Some(name);
        }
        let Some(name) = current.as_ref() else {
            continue;
        };
        if *name == UPGRADE {
            headers.append(name, value);
            continue;
        }
        if *name == CONNECTION
            || *name == EXPECT
            || *name == CONTENT_LENGTH
            || *name == TRANSFER_ENCODING
            || *name == TE
            || *name == TRAILER
            || is_hop_by_hop(name)
            || strip_named(name, &tokens)
        {
            continue;
        }
        if *name == X_FORWARDED_FOR {
            forwarded.push(value);
            continue;
        }
        if *name == HOST {
            host_seen = true;
        }
        headers.append(name, value);
    }

    if !host_seen && let Ok(value) = HeaderValue::from_str(upstream_authority) {
        headers.append(HOST, value);
    }
    append_forwarded_for(headers, forwarded, peer);
    headers.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
}

/// Copies the end-to-end response headers in place. Every `Set-Cookie` value remains its own entry.
pub fn filter_response_headers(headers: &mut HeaderMap) {
    let tokens = connection_tokens(headers);
    let old = std::mem::take(headers);
    let mut current: Option<HeaderName> = None;
    for (name, value) in old {
        if let Some(name) = name {
            current = Some(name);
        }
        let Some(name) = current.as_ref() else {
            continue;
        };
        if is_hop_by_hop(name) || strip_named(name, &tokens) || *name == CONNECTION {
            continue;
        }
        headers.append(name, value);
    }
}

/// Copies the headers of a `101 Switching Protocols` response. `Connection` and `Upgrade` are the
/// exception to hop-by-hop removal; body framing headers do not belong on a 101.
pub fn filter_handshake_response_headers(headers: &mut HeaderMap) {
    let tokens = connection_tokens(headers);
    let old = std::mem::take(headers);
    let mut current: Option<HeaderName> = None;
    for (name, value) in old {
        if let Some(name) = name {
            current = Some(name);
        }
        let Some(name) = current.as_ref() else {
            continue;
        };
        let is_handshake = *name == CONNECTION || *name == UPGRADE;
        let is_body_framing = *name == CONTENT_LENGTH
            || *name == TRANSFER_ENCODING
            || *name == TE
            || *name == TRAILER;
        if is_body_framing {
            continue;
        }
        if !is_handshake && (is_hop_by_hop(name) || strip_named(name, &tokens)) {
            continue;
        }
        headers.append(name, value);
    }
}

/// True when the client asks to upgrade through either required signal.
pub fn is_upgrade_attempt(headers: &HeaderMap) -> bool {
    headers.contains_key(UPGRADE) || connection_tokens(headers).contains(&UPGRADE)
}

/// True only for a WebSocket handshake: `Connection: Upgrade` and `Upgrade: websocket`.
pub fn is_websocket_upgrade(headers: &HeaderMap) -> bool {
    let connection_upgrade = connection_tokens(headers).contains(&UPGRADE);
    let upgrade_websocket = headers.get_all(UPGRADE).iter().any(|value| {
        value.to_str().is_ok_and(|value| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("websocket"))
        })
    });
    connection_upgrade && upgrade_websocket
}

#[cfg(test)]
mod tests {
    use http::HeaderMap;
    use http::header::{
        CONNECTION, CONTENT_LENGTH, EXPECT, PROXY_AUTHENTICATE, PROXY_AUTHORIZATION, TE, TRAILER,
        TRANSFER_ENCODING, UPGRADE,
    };
    use http::header::{HeaderName, HeaderValue};

    use super::{
        filter_handshake_response_headers, filter_request_headers, filter_response_headers,
        filter_upgrade_request_headers, is_upgrade_attempt, is_websocket_upgrade,
    };

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(
                HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    fn values(map: &HeaderMap, name: &str) -> Vec<String> {
        map.get_all(name)
            .iter()
            .map(|value| value.to_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn request_filter_strips_hop_by_hop_and_connection_tokens() {
        let mut map = headers(&[
            ("connection", "keep-alive, X-Remove, upgrade"),
            ("x-remove", "secret"),
            ("keep-alive", "timeout=5"),
            ("proxy-connection", "close"),
            ("te", "trailers"),
            ("trailer", "x-trailer"),
            ("transfer-encoding", "chunked"),
            ("proxy-authenticate", "Basic"),
            ("proxy-authorization", "Basic abc"),
            ("upgrade", "h2c"),
            ("expect", "100-continue"),
            ("host", "api.example"),
            ("content-length", "5"),
            ("content-type", "text/plain"),
            ("cookie", "a=b"),
            ("authorization", "Bearer token"),
            ("x-keep", "yes"),
            ("x-forwarded-for", "198.51.100.1"),
        ]);
        filter_request_headers(&mut map, "127.0.0.1".parse().unwrap(), "api:3100");

        for name in [
            CONNECTION,
            TE,
            TRAILER,
            TRANSFER_ENCODING,
            PROXY_AUTHENTICATE,
            PROXY_AUTHORIZATION,
            UPGRADE,
            EXPECT,
        ] {
            assert!(!map.contains_key(name.as_str()), "{name} should be removed");
        }
        for name in ["x-remove", "keep-alive", "proxy-connection"] {
            assert!(!map.contains_key(name), "{name} should be removed");
        }
        assert_eq!(values(&map, "host"), ["api.example"]);
        assert_eq!(values(&map, "content-length"), ["5"]);
        assert_eq!(values(&map, "content-type"), ["text/plain"]);
        assert_eq!(values(&map, "cookie"), ["a=b"]);
        assert_eq!(values(&map, "authorization"), ["Bearer token"]);
        assert_eq!(values(&map, "x-keep"), ["yes"]);
        assert_eq!(values(&map, "x-forwarded-for"), ["198.51.100.1, 127.0.0.1"]);
    }

    #[test]
    fn request_filter_preserves_duplicate_values_in_order() {
        let mut map = headers(&[("x-dup", "first"), ("x-dup", "second")]);
        filter_request_headers(&mut map, "127.0.0.1".parse().unwrap(), "api:3100");
        assert_eq!(values(&map, "x-dup"), ["first", "second"]);
    }

    #[test]
    fn request_filter_appends_to_the_last_xff_line_without_replacing_the_chain() {
        let mut map = headers(&[
            ("x-forwarded-for", "198.51.100.1, 203.0.113.5"),
            ("x-forwarded-for", "192.0.2.9"),
        ]);
        filter_request_headers(&mut map, "2001:db8::1".parse().unwrap(), "api:3100");
        assert_eq!(
            values(&map, "x-forwarded-for"),
            ["198.51.100.1, 203.0.113.5", "192.0.2.9, 2001:db8::1"]
        );
    }

    #[test]
    fn request_filter_adds_host_and_xff_when_missing() {
        let mut map = headers(&[]);
        filter_request_headers(&mut map, "127.0.0.1".parse().unwrap(), "api:3100");
        assert_eq!(values(&map, "host"), ["api:3100"]);
        assert_eq!(values(&map, "x-forwarded-for"), ["127.0.0.1"]);
    }

    #[test]
    fn response_filter_keeps_cookies_and_content_length_and_strips_hop_headers() {
        let expires = "session=abc; Path=/; Expires=Wed, 21 Oct 2015 07:28:00 GMT";
        let mut map = headers(&[
            ("connection", "close, X-Remove"),
            ("x-remove", "secret"),
            ("keep-alive", "timeout=5"),
            ("transfer-encoding", "chunked"),
            ("content-length", "10"),
            ("content-type", "text/plain"),
            ("location", "/next"),
            ("x-rakazo-build", "test"),
            ("set-auth-token", "token"),
            ("set-cookie", expires),
            ("set-cookie", "other=1; Path=/"),
        ]);
        filter_response_headers(&mut map);

        for name in [
            CONNECTION,
            TE,
            TRAILER,
            TRANSFER_ENCODING,
            PROXY_AUTHENTICATE,
            PROXY_AUTHORIZATION,
            UPGRADE,
            EXPECT,
        ] {
            assert!(!map.contains_key(name.as_str()), "{name} should be removed");
        }
        assert!(!map.contains_key("x-remove"));
        assert!(!map.contains_key("keep-alive"));
        assert_eq!(values(&map, "content-length"), ["10"]);
        assert_eq!(values(&map, "content-type"), ["text/plain"]);
        assert_eq!(values(&map, "location"), ["/next"]);
        assert_eq!(values(&map, "x-rakazo-build"), ["test"]);
        assert_eq!(values(&map, "set-auth-token"), ["token"]);
        assert_eq!(values(&map, "set-cookie"), [expires, "other=1; Path=/"]);
    }

    #[test]
    fn handshake_filter_keeps_connection_and_upgrade_and_drops_body_framing() {
        let mut map = headers(&[
            ("connection", "Upgrade"),
            ("upgrade", "websocket"),
            ("sec-websocket-accept", "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="),
            ("set-cookie", "session=abc; Path=/"),
            ("content-length", "0"),
            ("transfer-encoding", "chunked"),
            ("keep-alive", "timeout=5"),
        ]);
        filter_handshake_response_headers(&mut map);
        assert_eq!(values(&map, "connection"), ["Upgrade"]);
        assert_eq!(values(&map, "upgrade"), ["websocket"]);
        assert_eq!(
            values(&map, "sec-websocket-accept"),
            ["s3pPLMBiTxaQ9kYGzzhZRbK+xOo="]
        );
        assert_eq!(values(&map, "set-cookie"), ["session=abc; Path=/"]);
        assert!(!map.contains_key(CONTENT_LENGTH));
        assert!(!map.contains_key(TRANSFER_ENCODING));
        assert!(!map.contains_key("keep-alive"));
    }

    #[test]
    fn upgrade_detection_accepts_either_header_and_requires_both_signals_for_websocket() {
        assert!(is_upgrade_attempt(&headers(&[("connection", "Upgrade")])));
        assert!(is_upgrade_attempt(&headers(&[("upgrade", "websocket")])));
        assert!(!is_upgrade_attempt(&headers(&[(
            "connection",
            "keep-alive"
        )])));

        assert!(is_websocket_upgrade(&headers(&[
            ("connection", "keep-alive, Upgrade"),
            ("upgrade", "WebSocket"),
        ])));
        assert!(!is_websocket_upgrade(&headers(&[
            ("connection", "keep-alive"),
            ("upgrade", "websocket"),
        ])));
        assert!(!is_websocket_upgrade(&headers(&[
            ("connection", "Upgrade"),
            ("upgrade", "h2c"),
        ])));
    }

    #[test]
    fn upgrade_request_filter_keeps_handshake_headers_and_sets_connection_upgrade() {
        let mut map = headers(&[
            ("connection", "keep-alive, Upgrade, X-Remove"),
            ("upgrade", "websocket"),
            ("x-remove", "secret"),
            ("host", "api.example"),
            ("origin", "https://app.example"),
            ("authorization", "Bearer token"),
            ("cookie", "session=abc"),
            ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ("sec-websocket-version", "13"),
            ("content-length", "0"),
            ("x-forwarded-for", "198.51.100.1"),
        ]);
        filter_upgrade_request_headers(&mut map, "127.0.0.1".parse().unwrap(), "api:3100");
        assert_eq!(values(&map, "connection"), ["Upgrade"]);
        assert_eq!(values(&map, "upgrade"), ["websocket"]);
        assert_eq!(
            values(&map, "sec-websocket-key"),
            ["dGhlIHNhbXBsZSBub25jZQ=="]
        );
        assert_eq!(values(&map, "sec-websocket-version"), ["13"]);
        assert_eq!(values(&map, "origin"), ["https://app.example"]);
        assert_eq!(values(&map, "authorization"), ["Bearer token"]);
        assert_eq!(values(&map, "cookie"), ["session=abc"]);
        assert_eq!(values(&map, "x-forwarded-for"), ["198.51.100.1, 127.0.0.1"]);
        assert!(!map.contains_key("x-remove"));
        assert!(!map.contains_key(CONTENT_LENGTH));
    }

    #[test]
    fn headers_used_by_the_api_are_left_alone() {
        let mut map = headers(&[
            ("accept", "text/event-stream"),
            ("accept-language", "en-US"),
            ("accept-encoding", "gzip"),
            ("origin", "https://app.example"),
            ("referer", "https://app.example/"),
            ("user-agent", "test"),
            ("range", "bytes=0-10"),
            ("if-none-match", "\"abc\""),
            ("x-request-id", "req-1"),
            ("x-rakazo-space", "space-1"),
            ("x-real-ip", "198.51.100.9"),
        ]);
        filter_request_headers(&mut map, "127.0.0.1".parse().unwrap(), "api:3100");
        for name in [
            "accept",
            "accept-language",
            "accept-encoding",
            "origin",
            "referer",
            "user-agent",
            "range",
            "if-none-match",
            "x-request-id",
            "x-rakazo-space",
            "x-real-ip",
        ] {
            assert!(map.contains_key(name), "{name} should survive");
        }
        assert_eq!(values(&map, "x-real-ip"), ["198.51.100.9"]);
    }
}
