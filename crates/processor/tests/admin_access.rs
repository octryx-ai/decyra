use std::process::Command;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use decyra_processor::{Runtime, Settings, admin, router};
use tower::ServiceExt;

fn isolated() -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.env_clear()
        .env("DECYRA_BUNDLE", std::env::temp_dir())
        .env("TEST_CHILD", "1");
    cmd
}

async fn status(app: &Router, path: &str, bearer: Option<&str>) -> StatusCode {
    let mut builder = Request::get(path);
    if let Some(value) = bearer {
        builder = builder.header("authorization", format!("Bearer {value}"));
    }
    let request = builder.body(Body::empty()).unwrap();
    app.clone().oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn admin_routes() {
    if std::env::var_os("TEST_CHILD").is_none() {
        assert!(
            isolated()
                .args(["--exact", "admin_routes"])
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    let mut settings = Settings::from_env().unwrap();
    settings.listen = "0.0.0.0:0".parse().unwrap();
    let path = "/_decyra/metrics";
    let app = router(Runtime::new(settings.clone()));
    assert_eq!(status(&app, path, None).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        status(&app, "/_decyra/health", None).await,
        StatusCode::NO_CONTENT
    );
    settings.admin_listen = Some("[::]:0".parse().unwrap());
    let app = admin::router(Runtime::new(settings.clone()));
    assert_eq!(status(&app, path, None).await, StatusCode::UNAUTHORIZED);
    settings.admin_listen = Some("127.0.0.1:0".parse().unwrap());
    let app = admin::router(Runtime::new(settings.clone()));
    assert_eq!(status(&app, path, None).await, StatusCode::OK);
    check_tokens(settings, path).await;
}

async fn check_tokens(mut settings: Settings, path: &str) {
    settings.admin_token = Some(" ".to_owned());
    assert!(settings.clone().exposure_checked().is_err());
    let value = format!("test-{}", std::process::id());
    settings.admin_token = Some(value.clone());
    assert!(!format!("{settings:?}").contains(&value));
    let app = admin::router(Runtime::new(settings));
    assert_eq!(status(&app, path, None).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        status(&app, path, Some("wrong")).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(status(&app, path, Some(&value)).await, StatusCode::OK);
}

#[test]
fn blank_workbench_token() {
    if std::env::var_os("TEST_CHILD").is_some() {
        assert!(Settings::from_env().is_err_and(|e| e.to_string().contains("must not be blank")));
        return;
    }
    let success = isolated()
        .args(["--exact", "blank_workbench_token"])
        .env("DECYRA_WORKBENCH_LISTEN", "127.0.0.1:0")
        .env("DECYRA_WORKBENCH_TOKEN", " ")
        .status()
        .unwrap()
        .success();
    assert!(success);
}
