//! The upstream API address and the URLs the edge builds from it.
//!
//! Wave 0 does not modify, decode, or normalize the client's path and query. The upstream URL is
//! assembled as `http://authority` plus exactly those bytes.

use http::uri::{Authority, PathAndQuery, Scheme, Uri};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Upstream {
    uri: Uri,
    authority: Authority,
    host: String,
    port: u16,
}

impl Upstream {
    pub fn parse(value: &str) -> Result<Self, String> {
        let uri = value.parse::<Uri>().map_err(|error| format!("{error}"))?;
        if uri.scheme() != Some(&Scheme::HTTP) {
            return Err("scheme must be http; the edge has no TLS".to_string());
        }
        let authority = match uri.authority() {
            Some(authority) => authority.clone(),
            None => return Err("host and port are required".to_string()),
        };
        if authority.as_str().contains('@') {
            return Err("user information is not supported".to_string());
        }
        if !uri.path().is_empty() && uri.path() != "/" {
            return Err("a base path is not supported".to_string());
        }
        if uri.query().is_some() {
            return Err("a query is not supported".to_string());
        }
        let host = authority.host().to_string();
        if host.is_empty() {
            return Err("host is required".to_string());
        }
        let port = authority.port_u16().unwrap_or(80);
        Ok(Self {
            uri,
            authority,
            host,
            port,
        })
    }

    pub fn uri(&self) -> &Uri {
        &self.uri
    }

    pub fn authority(&self) -> &str {
        self.authority.as_str()
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Builds the absolute URL of an ordinary upstream request from the client's raw path and
    /// query.
    pub fn absolute_uri(&self, path_and_query: &PathAndQuery) -> Result<Uri, String> {
        let raw = path_and_query.as_str();
        if !raw.starts_with('/') {
            return Err(format!("unsupported request target {raw:?}"));
        }
        format!("http://{}{raw}", self.authority)
            .parse::<Uri>()
            .map_err(|error| format!("{error}"))
    }

    /// Builds the origin-form target used by a dedicated upgrade connection.
    pub fn origin_uri(&self, path_and_query: &PathAndQuery) -> Result<Uri, String> {
        let raw = path_and_query.as_str();
        if !raw.starts_with('/') {
            return Err(format!("unsupported request target {raw:?}"));
        }
        raw.parse::<Uri>().map_err(|error| format!("{error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::Upstream;

    #[test]
    fn parses_plain_http_authority() {
        let upstream = Upstream::parse("http://api:3100").unwrap();
        assert_eq!(upstream.authority(), "api:3100");
        assert_eq!(upstream.host(), "api");
        assert_eq!(upstream.port(), 3100);
    }

    #[test]
    fn defaults_to_port_80() {
        let upstream = Upstream::parse("http://127.0.0.1").unwrap();
        assert_eq!(upstream.port(), 80);
    }

    #[test]
    fn rejects_https_and_missing_host() {
        assert!(Upstream::parse("https://api:3100").is_err());
        assert!(Upstream::parse("http://").is_err());
    }

    #[test]
    fn rejects_base_paths_queries_and_user_information() {
        assert!(Upstream::parse("http://api:3100/base").is_err());
        assert!(Upstream::parse("http://api:3100?x=1").is_err());
        assert!(Upstream::parse("http://user:pass@api:3100").is_err());
    }

    #[test]
    fn absolute_uri_preserves_raw_path_and_query() {
        let upstream = Upstream::parse("http://api:3100").unwrap();
        for raw in ["/api/x%2Fy?z=1", "//double", "/trailing?", "/a/%2e%2e/b"] {
            let path = raw.parse::<http::uri::PathAndQuery>().unwrap();
            let uri = upstream.absolute_uri(&path).unwrap();
            assert_eq!(uri.path_and_query().map(|value| value.as_str()), Some(raw));
        }
    }

    #[test]
    fn origin_uri_preserves_raw_path_and_query() {
        let upstream = Upstream::parse("http://api:3100").unwrap();
        let path = "/api/devices/connect?token=x%2Fy"
            .parse::<http::uri::PathAndQuery>()
            .unwrap();
        let uri = upstream.origin_uri(&path).unwrap();
        assert_eq!(
            uri.path_and_query().map(|value| value.as_str()),
            Some(path.as_str())
        );
    }

    #[test]
    fn rejects_authority_form_targets() {
        let upstream = Upstream::parse("http://api:3100").unwrap();
        let path = "*".parse::<http::uri::PathAndQuery>().unwrap();
        assert!(upstream.absolute_uri(&path).is_err());
        assert!(upstream.origin_uri(&path).is_err());
    }
}
