//! Run the test stand on 127.0.0.1:<port> (default 18080) for manual checks.
#[tokio::main]
async fn main() {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(18080);
    let addr = easytools_stand::Stand::default()
        .serve(([127, 0, 0, 1], port).into())
        .await
        .expect("bind");
    eprintln!("easytools-stand on http://{addr}/f/<name>?size=N");
    std::future::pending::<()>().await;
}
