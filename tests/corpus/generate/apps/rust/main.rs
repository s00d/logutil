use actix_web::{middleware::Logger, web, App, HttpRequest, HttpResponse, HttpServer};
use std::{fs::File, sync::Mutex, time::Duration};
use tracing_subscriber::fmt;

fn traced() {
    let span = tracing::info_span!("checkout", user = "alice");
    let _g = span.enter();
    for n in 1..=50u32 {
        let customer = format!("café №{n}");
        match n {
            _ if n % 10 == 0 => tracing::error!(order = n, error = "payment declined", "charge failed"),
            _ if n % 10 == 5 => tracing::warn!(order = n, "stock is low: {n} left"),
            _ if n % 10 == 7 => tracing::debug!(order = n, "cache miss key=order:{n}"),
            33 => tracing::info!(order = n, "first line\nsecond line"),
            _ => tracing::info!(order = n, customer, duration_ms = n * 3, "order {n} created"),
        }
    }
}
fn logged() {
    for n in 1..=50u32 {
        match n {
            _ if n % 10 == 0 => log::error!("charge failed: payment {n} declined"),
            _ if n % 10 == 5 => log::warn!("stock is low: {n} left"),
            _ if n % 10 == 7 => log::debug!("cache miss key=order:{n}"),
            33 => log::info!("first line\nsecond line"),
            _ => log::info!("order {n} created for café №{n}"),
        }
    }
}
async fn answer(r: HttpRequest) -> HttpResponse {
    if r.path() == "/slow" { actix_web::rt::time::sleep(Duration::from_millis(1100)).await; }
    let s = r.path().strip_prefix("/status/").and_then(|s| s.parse().ok()).unwrap_or(200);
    HttpResponse::build(actix_web::http::StatusCode::from_u16(s).unwrap()).body("ok")
}
#[actix_web::main]
async fn main() -> std::io::Result<()> {
    let f = |n: &str| Mutex::new(File::create(format!("/logs/{n}.log")).unwrap());
    let b = || fmt().with_max_level(tracing::Level::DEBUG).with_ansi(false);
    tracing::subscriber::with_default(b().with_writer(f("tracing.full")).finish(), traced);
    tracing::subscriber::with_default(b().compact().with_writer(f("tracing.compact")).finish(), traced);
    tracing::subscriber::with_default(b().json().with_writer(f("tracing.json")).finish(), traced);
    tracing::subscriber::with_default(b().pretty().with_ansi(false).with_writer(f("tracing.pretty")).finish(), traced);
    tracing::subscriber::with_default(fmt().with_max_level(tracing::Level::DEBUG).with_ansi(true).with_writer(f("tracing.colour")).finish(), traced);
    // stderr is redirected to env_logger.log; actix logs through the same logger
    env_logger::Builder::new().parse_filters("debug,actix=info,actix_web=info,actix_server=info,actix_http=info,mio=info,polling=info").init();
    logged();
    HttpServer::new(|| App::new().wrap(Logger::default()).default_service(web::to(answer))).workers(1).bind(("0.0.0.0", 80))?.run().await
}
