//! The public integration-claims route.
//!
//! `GET /api/v1/integration-claims` reads approved claims from `plugin_submissions`, keeps the
//! newest row per non-empty claim, and skips a row with no website. The response is
//! `{"claims":[{"slug","website"}]}` with `cache-control: public, max-age=300`; `HEAD` answers
//! the same status and headers without a body. A recognised database outage answers Node's
//! `503 Service Unavailable` with `Retry-After: 5`; every other failure is a sanitized `500`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use sqlx::{PgPool, Row};

pub const INTEGRATION_CLAIMS_PATH: &str = "/api/v1/integration-claims";
pub const CACHE_CONTROL: &str = "public, max-age=300";
pub const RETRY_AFTER_SECONDS: &str = "5";

const SERVICE_UNAVAILABLE: &str = "Service Unavailable";
const INTERNAL_SERVER_ERROR: &str = "Internal Server Error";
const TEXT_PLAIN_UTF8: &str = "text/plain; charset=UTF-8";

const QUERY: &str = r#"SELECT claim, website
FROM plugin_submissions
WHERE status = 'approved' AND claim IS NOT NULL
ORDER BY "reviewedAt" DESC"#;

/// PostgreSQL and connection codes Node treats as the database being unavailable: failover,
/// shutdown or startup, lost connections, and too many connections.
const UNAVAILABLE_DATABASE_CODES: [&str; 10] = [
    "08000", "08001", "08003", "08004", "08006", "25006", "53300", "57P01", "57P02", "57P03",
];

/// One selected row, before deduplication.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaimRow {
    pub claim: Option<String>,
    pub website: Option<String>,
}

/// One published claim. Field order is `slug`, then `website`, matching Node's JSON.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct IntegrationClaim {
    pub slug: String,
    pub website: String,
}

#[derive(Serialize)]
struct ClaimsBody {
    claims: Vec<IntegrationClaim>,
}

type LoadFuture =
    Pin<Box<dyn Future<Output = Result<Vec<ClaimRow>, sqlx::Error>> + Send + 'static>>;
type Load = dyn Fn() -> LoadFuture + Send + Sync;

/// A deferred read of the rows, in the database's order. The loader seam keeps route tests
/// independent of PostgreSQL.
#[derive(Clone)]
pub struct Claims {
    load: Arc<Load>,
}

impl Claims {
    pub fn new<F, Fut>(load: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Vec<ClaimRow>, sqlx::Error>> + Send + 'static,
    {
        Self {
            load: Arc::new(move || Box::pin(load())),
        }
    }

    pub fn from_pool(pool: PgPool) -> Self {
        Self::new(move || {
            let pool = pool.clone();
            async move { fetch(&pool).await }
        })
    }

    pub async fn rows(&self) -> Result<Vec<ClaimRow>, sqlx::Error> {
        (self.load)().await
    }
}

#[derive(Clone)]
pub struct ClaimsState {
    claims: Arc<Claims>,
}

impl ClaimsState {
    pub fn new(claims: Claims) -> Self {
        Self {
            claims: Arc::new(claims),
        }
    }
}

pub fn router(state: ClaimsState) -> Router {
    Router::new()
        .route(INTEGRATION_CLAIMS_PATH, get(integration_claims))
        .method_not_allowed_fallback(not_found)
        .with_state(state)
}

async fn integration_claims(State(state): State<ClaimsState>) -> Response {
    match state.claims.rows().await {
        Ok(rows) => (
            [(header::CACHE_CONTROL, CACHE_CONTROL)],
            Json(ClaimsBody {
                claims: dedupe_claims(rows),
            }),
        )
            .into_response(),
        Err(error) if is_database_outage(&error) => {
            let mut response = text_response(StatusCode::SERVICE_UNAVAILABLE, SERVICE_UNAVAILABLE);
            response.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from_static(RETRY_AFTER_SECONDS),
            );
            response
        }
        // Never include SQL, the connection string, or a driver message in the answer.
        Err(_) => text_response(StatusCode::INTERNAL_SERVER_ERROR, INTERNAL_SERVER_ERROR),
    }
}

/// Node's `databaseOutage.failed` treats a pool checkout timeout, a closed or crashed
/// connection, a database communication error, and the failover/shutdown/connection SQLSTATEs as
/// an outage. Everything else is a query failure.
fn is_database_outage(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::WorkerCrashed => true,
        sqlx::Error::Io(_) => true,
        sqlx::Error::Database(database) => database
            .code()
            .is_some_and(|code| UNAVAILABLE_DATABASE_CODES.contains(&code.as_ref())),
        _ => false,
    }
}

fn text_response(status: StatusCode, body: &'static str) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(TEXT_PLAIN_UTF8),
    );
    response
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

async fn fetch(pool: &PgPool) -> Result<Vec<ClaimRow>, sqlx::Error> {
    let rows = sqlx::query(QUERY).fetch_all(pool).await?;
    rows.into_iter()
        .map(|row| {
            Ok(ClaimRow {
                claim: row.try_get("claim")?,
                website: row.try_get("website")?,
            })
        })
        .collect()
}

/// Node's `approvedIntegrationClaims` keeps the first row per truthy claim and skips a row with
/// no website. Rows arrive newest first, so the first row wins.
pub fn dedupe_claims(rows: impl IntoIterator<Item = ClaimRow>) -> Vec<IntegrationClaim> {
    let mut claims = Vec::new();
    let mut claimed = std::collections::HashSet::new();
    for row in rows {
        let (Some(claim), Some(website)) = (row.claim, row.website) else {
            continue;
        };
        if claim.is_empty() || website.is_empty() || !claimed.insert(claim.clone()) {
            continue;
        }
        claims.push(IntegrationClaim {
            slug: claim,
            website,
        });
    }
    claims
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::error::Error as StdError;
    use std::fmt;
    use std::io;

    use sqlx::error::{DatabaseError, ErrorKind};

    use super::{ClaimRow, IntegrationClaim, dedupe_claims, is_database_outage};

    #[derive(Debug)]
    struct SyntheticDatabaseError(&'static str);

    impl fmt::Display for SyntheticDatabaseError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(formatter, "synthetic database error {}", self.0)
        }
    }

    impl StdError for SyntheticDatabaseError {}

    impl DatabaseError for SyntheticDatabaseError {
        fn message(&self) -> &str {
            "synthetic database error"
        }

        fn code(&self) -> Option<Cow<'_, str>> {
            Some(Cow::Borrowed(self.0))
        }

        fn as_error(&self) -> &(dyn StdError + Send + Sync + 'static) {
            self
        }

        fn as_error_mut(&mut self) -> &mut (dyn StdError + Send + Sync + 'static) {
            self
        }

        fn into_error(self: Box<Self>) -> Box<dyn StdError + Send + Sync + 'static> {
            self
        }

        fn kind(&self) -> ErrorKind {
            ErrorKind::Other
        }
    }

    fn row(claim: Option<&str>, website: Option<&str>) -> ClaimRow {
        ClaimRow {
            claim: claim.map(str::to_string),
            website: website.map(str::to_string),
        }
    }

    fn claim(slug: &str, website: &str) -> IntegrationClaim {
        IntegrationClaim {
            slug: slug.to_string(),
            website: website.to_string(),
        }
    }

    #[test]
    fn empty_rows_produce_no_claims() {
        assert!(dedupe_claims(Vec::new()).is_empty());
    }

    #[test]
    fn one_row_produces_one_claim() {
        assert_eq!(
            dedupe_claims([row(Some("acme"), Some("https://acme.test"))]),
            [claim("acme", "https://acme.test")]
        );
    }

    #[test]
    fn a_duplicate_claim_keeps_the_first_newest_row() {
        assert_eq!(
            dedupe_claims([
                row(Some("acme"), Some("https://newest.test")),
                row(Some("acme"), Some("https://older.test")),
                row(Some("acme"), Some("https://oldest.test")),
            ]),
            [claim("acme", "https://newest.test")]
        );
    }

    #[test]
    fn rows_without_a_website_or_a_claim_are_skipped() {
        assert_eq!(
            dedupe_claims([
                row(None, Some("https://no-claim.test")),
                row(Some(""), Some("https://empty-claim.test")),
                row(Some("no-website"), None),
                row(Some("empty-website"), Some("")),
                row(Some("kept"), Some("https://kept.test")),
            ]),
            [claim("kept", "https://kept.test")]
        );
    }

    #[test]
    fn the_database_order_is_preserved_between_claims() {
        assert_eq!(
            dedupe_claims([
                row(Some("beta"), Some("https://beta.test")),
                row(Some("acme"), Some("https://acme.test")),
                row(Some("beta"), Some("https://beta-old.test")),
            ]),
            [
                claim("beta", "https://beta.test"),
                claim("acme", "https://acme.test"),
            ]
        );
    }

    #[test]
    fn an_empty_claim_does_not_reserve_the_slug() {
        assert_eq!(
            dedupe_claims([
                row(Some(""), Some("https://ignored.test")),
                row(Some("acme"), Some("https://acme.test")),
            ]),
            [claim("acme", "https://acme.test")]
        );
    }

    #[test]
    fn recognized_database_outages_follow_node() {
        for error in [
            sqlx::Error::PoolTimedOut,
            sqlx::Error::PoolClosed,
            sqlx::Error::WorkerCrashed,
            sqlx::Error::Io(io::Error::from(io::ErrorKind::ConnectionRefused)),
            sqlx::Error::database(SyntheticDatabaseError("08000")),
            sqlx::Error::database(SyntheticDatabaseError("08001")),
            sqlx::Error::database(SyntheticDatabaseError("08003")),
            sqlx::Error::database(SyntheticDatabaseError("08004")),
            sqlx::Error::database(SyntheticDatabaseError("08006")),
            sqlx::Error::database(SyntheticDatabaseError("25006")),
            sqlx::Error::database(SyntheticDatabaseError("53300")),
            sqlx::Error::database(SyntheticDatabaseError("57P01")),
            sqlx::Error::database(SyntheticDatabaseError("57P02")),
            sqlx::Error::database(SyntheticDatabaseError("57P03")),
        ] {
            assert!(is_database_outage(&error), "{error}");
        }
    }

    #[test]
    fn other_query_failures_are_not_outages() {
        for error in [
            sqlx::Error::Protocol("synthetic protocol detail".into()),
            sqlx::Error::RowNotFound,
            sqlx::Error::ColumnNotFound("website".into()),
            sqlx::Error::database(SyntheticDatabaseError("42501")),
            sqlx::Error::database(SyntheticDatabaseError("40001")),
        ] {
            assert!(!is_database_outage(&error), "{error}");
        }
    }
}
