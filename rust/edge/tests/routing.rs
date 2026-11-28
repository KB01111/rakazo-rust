mod support;

use std::time::Duration;

use bytes::Bytes;
use http::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use http::{HeaderValue, Request, StatusCode};
use hyper::body::Incoming;
use support::{Edge, TestClient, Upstream, body_empty, body_full, response, wait_until};

const HEALTH_BODY: &[u8] = br#"{"ok":true}"#;

fn routes(health_url: &str) -> String {
    format!(
        r#"
[upstreams]
health = "{health_url}"

[routes]
"GET /health" = {{ mode = "on", upstream = "health" }}
"GET /ready" = {{ mode = "on", upstream = "health" }}
"HEAD /ready" = {{ mode = "on", upstream = "health" }}
"GET /api/v1/integration-claims" = {{ mode = "on", upstream = "health" }}
"#,
    )
}

async fn upstreams() -> (Upstream, Upstream) {
    let node = Upstream::start(|request: Request<Incoming>, _peer| async move {
        let target = request
            .uri()
            .path_and_query()
            .map(|value| value.as_str().to_string())
            .unwrap_or_default();
        let mut response = response(StatusCode::OK, body_full(Bytes::from(target)));
        response
            .headers_mut()
            .insert("x-upstream", HeaderValue::from_static("node"));
        response
    })
    .await;
    let health = Upstream::start(|request: Request<Incoming>, _peer| async move {
        let mut response = response(StatusCode::OK, body_full(Bytes::from_static(HEALTH_BODY)));
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        response
            .headers_mut()
            .insert("x-upstream", HeaderValue::from_static("health"));
        if request.uri().query().is_some() {
            response
                .headers_mut()
                .insert("x-health-query", HeaderValue::from_static("present"));
        }
        response
    })
    .await;
    (node, health)
}

#[tokio::test]
async fn exact_health_and_ready_use_the_health_upstream() {
    let (node, health) = upstreams().await;
    let edge = Edge::start_routed(&node.url(), &routes(&health.url())).await;
    let client = TestClient::new();

    for (method, path) in [
        ("GET", "/health"),
        ("HEAD", "/health"),
        ("GET", "/ready"),
        ("HEAD", "/ready"),
    ] {
        let result = client
            .send(edge.addr, method, path, &[], body_empty())
            .await
            .unwrap();
        assert_eq!(result.status, StatusCode::OK, "{method} {path}");
        assert_eq!(
            result.header("x-upstream"),
            Some("health"),
            "{method} {path}"
        );
        assert_eq!(
            result.header("content-type"),
            Some("application/json"),
            "{method} {path}"
        );
        assert!(result.header("x-health-query").is_none(), "{method} {path}");
        if method == "HEAD" {
            assert!(result.body.is_empty(), "{method} {path}");
        } else {
            assert_eq!(
                result.body,
                Bytes::from_static(HEALTH_BODY),
                "{method} {path}"
            );
        }
    }

    let health_targets = health
        .records()
        .iter()
        .map(|record| {
            record
                .uri
                .path_and_query()
                .map(|value| value.as_str().to_string())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    assert_eq!(health_targets, ["/health", "/health", "/ready", "/ready"]);
    assert!(
        node.records().is_empty(),
        "exact health routes must not reach Node"
    );

    edge.stop().await;
    node.stop().await;
    health.stop().await;
}

#[tokio::test]
async fn exact_integration_claims_uses_the_health_upstream_and_variants_stay_on_node() {
    let (node, health) = upstreams().await;
    let edge = Edge::start_routed(&node.url(), &routes(&health.url())).await;
    let client = TestClient::new();

    for method in ["GET", "HEAD"] {
        let result = client
            .send(
                edge.addr,
                method,
                "/api/v1/integration-claims",
                &[],
                body_empty(),
            )
            .await
            .unwrap();
        assert_eq!(result.status, StatusCode::OK, "{method}");
        assert_eq!(result.header("x-upstream"), Some("health"), "{method}");
        assert_eq!(
            result.header("content-type"),
            Some("application/json"),
            "{method}"
        );
        if method == "HEAD" {
            assert!(result.body.is_empty(), "{method}");
        } else {
            assert_eq!(result.body, Bytes::from_static(HEALTH_BODY), "{method}");
        }
    }

    let fallbacks = [
        ("POST", "/api/v1/integration-claims"),
        ("OPTIONS", "/api/v1/integration-claims"),
        ("GET", "/api/v1/integration-claims/"),
        ("GET", "/API/v1/integration-claims"),
        ("GET", "/api/v1/INTEGRATION-CLAIMS"),
        ("GET", "/api/v1/integration%2Dclaims"),
        ("GET", "/api/v1/integration-claims?x=1"),
        ("GET", "/api/v1/integration-claims?"),
        ("GET", "/api/v1/integration-claims/confirm"),
    ];
    for (method, path) in fallbacks {
        let result = client
            .send(edge.addr, method, path, &[], body_empty())
            .await
            .unwrap();
        assert_eq!(result.status, StatusCode::OK, "{method} {path}");
        assert_eq!(result.header("x-upstream"), Some("node"), "{method} {path}");
        assert_eq!(result.body, Bytes::from(path), "{method} {path}");
    }

    let health_targets = health
        .records()
        .iter()
        .map(|record| {
            record
                .uri
                .path_and_query()
                .map(|value| value.as_str().to_string())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        health_targets,
        ["/api/v1/integration-claims", "/api/v1/integration-claims"]
    );
    let node_targets = node
        .records()
        .iter()
        .map(|record| {
            record
                .uri
                .path_and_query()
                .map(|value| value.as_str().to_string())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        node_targets,
        fallbacks
            .iter()
            .map(|(_, path)| path.to_string())
            .collect::<Vec<_>>()
    );

    edge.stop().await;
    node.stop().await;
    health.stop().await;
}

#[tokio::test]
async fn every_inexact_or_other_request_stays_on_node() {
    let (node, health) = upstreams().await;
    let edge = Edge::start_routed(&node.url(), &routes(&health.url())).await;
    let client = TestClient::new();

    let fallbacks = [
        ("GET", "/health?x=1"),
        ("GET", "/health?"),
        ("GET", "/health/"),
        ("GET", "/HEALTH"),
        ("GET", "/%68ealth"),
        ("GET", "//health"),
        ("POST", "/health"),
        ("OPTIONS", "/health"),
        ("QUERY", "/health"),
        ("GET", "/api/health?x=1"),
    ];
    for (method, path) in fallbacks {
        let result = client
            .send(edge.addr, method, path, &[], body_empty())
            .await
            .unwrap();
        assert_eq!(result.status, StatusCode::OK, "{method} {path}");
        assert_eq!(result.header("x-upstream"), Some("node"), "{method} {path}");
        assert_eq!(result.body, Bytes::from(path), "{method} {path}");
    }

    for path in ["/internal", "/internal/health", "/%69nternal/health"] {
        let result = client
            .send(edge.addr, "GET", path, &[], body_empty())
            .await
            .unwrap();
        assert_eq!(result.status, StatusCode::NOT_FOUND, "{path}");
    }

    let seen = node
        .records()
        .iter()
        .map(|record| {
            record
                .uri
                .path_and_query()
                .map(|value| value.as_str().to_string())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    let expected = fallbacks
        .iter()
        .map(|(_, path)| path.to_string())
        .collect::<Vec<_>>();
    assert_eq!(seen, expected);
    assert!(
        health.records().is_empty(),
        "fallback requests must not reach the health upstream"
    );

    edge.stop().await;
    node.stop().await;
    health.stop().await;
}

#[tokio::test]
async fn routing_preserves_headers_cookies_xff_and_streaming_on_fallback() {
    let node = Upstream::start(|request: Request<Incoming>, _peer| async move {
        let mut response = response(StatusCode::OK, body_full(Bytes::from_static(b"streamed")));
        response.headers_mut().append(
            SET_COOKIE,
            HeaderValue::from_static("first=1; Path=/; HttpOnly"),
        );
        response.headers_mut().append(
            SET_COOKIE,
            HeaderValue::from_static("second=2; Path=/; Expires=Wed, 21 Oct 2015 07:28:00 GMT"),
        );
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        if request.headers().contains_key(COOKIE) {
            response
                .headers_mut()
                .insert("x-forwarded-cookie", HeaderValue::from_static("present"));
        }
        response
    })
    .await;
    let health = Upstream::start(|_request: Request<Incoming>, _peer| async move {
        response(StatusCode::OK, body_full(Bytes::from_static(HEALTH_BODY)))
    })
    .await;
    let edge = Edge::start_routed(&node.url(), &routes(&health.url())).await;
    let client = TestClient::new();

    let result = client
        .send(
            edge.addr,
            "GET",
            "/api/echo?x=1",
            &[
                ("x-custom", "first"),
                ("x-custom", "second"),
                ("cookie", "session=abc; other=1"),
                ("authorization", "Bearer token"),
                ("x-forwarded-for", "198.51.100.1"),
            ],
            body_empty(),
        )
        .await
        .unwrap();
    assert_eq!(result.status, StatusCode::OK);
    assert_eq!(result.body, Bytes::from_static(b"streamed"));
    assert_eq!(result.header_values("set-cookie").len(), 2);
    assert_eq!(result.header("x-forwarded-cookie"), Some("present"));

    let record = node.last().unwrap();
    assert_eq!(record.method, "GET");
    assert_eq!(
        record.uri.path_and_query().map(|value| value.as_str()),
        Some("/api/echo?x=1")
    );
    assert_eq!(record.header_values("x-custom"), ["first", "second"]);
    assert_eq!(record.header("cookie"), Some("session=abc; other=1"));
    assert_eq!(record.header("authorization"), Some("Bearer token"));
    assert_eq!(
        record.header("x-forwarded-for"),
        Some("198.51.100.1, 127.0.0.1")
    );
    assert!(record.header("host").is_some());

    edge.stop().await;
    node.stop().await;
    health.stop().await;
}

#[tokio::test]
async fn an_upgrade_attempt_on_a_routed_health_path_is_still_denied() {
    let (node, health) = upstreams().await;
    let edge = Edge::start_routed(&node.url(), &routes(&health.url())).await;
    let client = TestClient::new();

    let result = client
        .send(
            edge.addr,
            "GET",
            "/health",
            &[("connection", "Upgrade"), ("upgrade", "websocket")],
            body_empty(),
        )
        .await
        .unwrap();
    assert_eq!(result.status, StatusCode::NOT_FOUND);
    assert!(
        wait_until(
            || node.records().is_empty() && health.records().is_empty(),
            Duration::from_millis(200)
        )
        .await,
        "an upgrade attempt must not be forwarded"
    );

    edge.stop().await;
    node.stop().await;
    health.stop().await;
}
