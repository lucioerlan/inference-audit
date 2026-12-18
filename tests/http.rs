use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use inference_audit::{
    keys::Keys,
    service::{Service, app, management},
};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

#[tokio::test]
async fn error_paths_never_echo_values() {
    let token = "a1".repeat(32);
    let tenant = Uuid::new_v4();
    let doc = serde_json::json!({"active":1,"signing":[{"id":1,"key_hex":"01".repeat(32)}],
        "producers":[{"tenant":tenant,"token_sha256":hex::encode(Sha256::digest(token.as_bytes()))}]});
    let keys = Keys::parse(&serde_json::to_vec(&doc).unwrap()).unwrap();
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://localhost/unused")
        .unwrap();
    let s = Service::new(pool, keys, 4, 1).unwrap();
    for (header, body, status) in [
        (
            "Bearer untrusted".to_owned(),
            "{}".to_owned(),
            StatusCode::UNAUTHORIZED,
        ),
        (
            format!("Bearer {token}"),
            "{\"prompt\":\"private-text\"}".to_owned(),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("Bearer {token}"),
            "x".repeat(65_537),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ] {
        let req = Request::post("/v1/batches")
            .header("Authorization", header)
            .header("Content-Type", "application/json")
            .body(Body::from(body))
            .unwrap();
        let response = app(s.clone()).oneshot(req).await.unwrap();
        assert_eq!(response.status(), status);
        assert!(
            to_bytes(response.into_body(), 256)
                .await
                .unwrap()
                .is_empty()
        );
    }
    let response = management(s)
        .oneshot(Request::get("/metrics").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let body = to_bytes(response.into_body(), 65_536).await.unwrap();
    let text = std::str::from_utf8(&body).unwrap();
    assert!(text.contains("audit_requests_total"));
    for forbidden in [token, tenant.to_string(), "private-text".into()] {
        assert!(!text.contains(forbidden.as_str()));
    }
}
