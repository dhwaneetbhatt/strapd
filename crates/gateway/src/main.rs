#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::main]
async fn main() -> std::process::ExitCode {
    strapd_gateway::main().await
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() -> std::process::ExitCode {
    eprintln!("strapd-gateway supports macOS and Linux");
    std::process::ExitCode::FAILURE
}
