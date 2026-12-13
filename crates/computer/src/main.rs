use std::process::ExitCode;

#[cfg(all(unix, any(test, target_os = "linux")))]
mod transport;
#[cfg(all(unix, any(test, target_os = "linux")))]
mod workspace;

#[cfg(target_os = "linux")]
mod worker;

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    if cfg!(all(
        target_arch = "x86_64",
        target_env = "musl",
        target_feature = "crt-static"
    )) && worker::run().is_ok()
    {
        return ExitCode::SUCCESS;
    }
    // Never write the script, environment or a partial reply to a service log.
    ExitCode::FAILURE
}
