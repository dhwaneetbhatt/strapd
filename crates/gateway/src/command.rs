use std::{
    ffi::OsString,
    fs::DirBuilder,
    io::Write,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
    time::Duration,
};

use clap::{Parser, Subcommand, ValueEnum};
use tempfile::NamedTempFile;
use tokio::{
    net::TcpListener,
    process::Command,
    signal::unix::{SignalKind, signal},
    sync::oneshot,
};

use crate::{
    protocol::Provider,
    proxy::Proxy,
    registry::{Registry, SessionMode, project_key},
    store::{self, Store},
};

type Error = &'static str;

#[derive(Parser)]
#[command(version, about = "Local redaction gateway for coding agents")]
struct Args {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Run one coding agent through the gateway.
    Run {
        /// Use a project vault for a client that sends no session identifier.
        #[arg(long)]
        without_session_id: bool,
        #[arg(last = true, required = true, num_args = 1..)]
        agent: Vec<OsString>,
    },
    /// Print a loopback base URL and listen until interrupted.
    Serve {
        /// Use one in-memory vault for a client that sends no session identifier.
        #[arg(long)]
        without_session_id: bool,
        #[arg(long, value_enum, default_value = "claude")]
        provider: Agent,
        #[arg(long)]
        upstream: Option<String>,
    },
    /// Manage locally encrypted session vaults.
    Sessions {
        #[command(subcommand)]
        command: Sessions,
    },
}

#[derive(Subcommand)]
enum Sessions {
    Prune,
    Rm {
        /// Session identifier as reported by the client.
        #[arg(required_unless_present = "project", conflicts_with = "project")]
        session: Option<String>,
        /// Directory used as the fallback session identifier.
        #[arg(long)]
        project: Option<PathBuf>,
        #[arg(long, value_enum, default_value = "claude")]
        provider: Agent,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Agent {
    Claude,
    Codex,
}

impl Agent {
    fn from_program(program: &OsString) -> Result<Self, Error> {
        match Path::new(program)
            .file_name()
            .and_then(|name| name.to_str())
        {
            Some("claude") => Ok(Self::Claude),
            Some("codex") => Ok(Self::Codex),
            _ => Err("unsupported agent (supported: claude, codex)"),
        }
    }

    fn provider(self) -> Provider {
        match self {
            Self::Claude => Provider::Anthropic,
            Self::Codex => Provider::Responses,
        }
    }

    fn upstream(self, api_key: bool) -> String {
        let (variable, default) = match self {
            Self::Claude => ("ANTHROPIC_BASE_URL", "https://api.anthropic.com"),
            Self::Codex if api_key => ("OPENAI_BASE_URL", "https://api.openai.com/v1"),
            Self::Codex => return "https://chatgpt.com/backend-api/codex".into(),
        };
        std::env::var(variable).unwrap_or_else(|_| default.into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CodexAuth {
    Environment,
    SavedApiKey,
    ChatGpt,
}

impl CodexAuth {
    async fn detect(program: &OsString) -> Result<Self, Error> {
        if openai_api_key_set() {
            return Ok(Self::Environment);
        }
        let output = Command::new(program)
            .args(["login", "status"])
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|_| "could not check Codex login")?;
        if output.status.success()
            && let Some(auth) =
                Self::from_status(&output.stderr).or_else(|| Self::from_status(&output.stdout))
        {
            return Ok(auth);
        }
        Err("Codex needs an OpenAI API key or a ChatGPT login")
    }

    fn from_status(output: &[u8]) -> Option<Self> {
        String::from_utf8_lossy(output).lines().find_map(|line| {
            if line.starts_with("API key configured - ")
                || line.starts_with("Logged in using an API key")
            {
                Some(Self::SavedApiKey)
            } else if line == "Logged in using ChatGPT" {
                Some(Self::ChatGpt)
            } else {
                None
            }
        })
    }
}

fn openai_api_key_set() -> bool {
    std::env::var_os("OPENAI_API_KEY").is_some_and(|key| !key.is_empty())
}

async fn check_codex_policy(program: &OsString) -> Result<(), Error> {
    if Path::new("/etc/codex/managed_config.toml")
        .try_exists()
        .map_err(|_| "could not check managed Codex configuration")?
        || has_macos_managed_config()
    {
        return Err("managed Codex configuration can override gateway routing");
    }
    let mut check = Command::new(program);
    check
        .args(["app-server", "--print-startup-config"])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(10), check.output())
        .await
        .map_err(|_| "Codex routing policy check timed out")?
        .map_err(|_| "could not check Codex routing policy")?;
    if !output.status.success() {
        return Err("could not check Codex routing policy");
    }
    validate_codex_policy(&output.stdout)
}

fn validate_codex_policy(output: &[u8]) -> Result<(), Error> {
    let output: serde_json::Value =
        serde_json::from_slice(output).map_err(|_| "invalid Codex routing policy")?;
    let requirements = output["configRequirements"]
        .get("requirements")
        .filter(|value| value.is_null() || value.is_object())
        .ok_or("invalid Codex routing policy")?;
    if !requirements["modelProvider"].is_null()
        || requirements["modelProviders"].get("strapd").is_some()
        || requirements["featureRequirements"]["tui_multi_backend"] == true
        || requirements["featureRequirements"]["enable_request_compression"] == true
    {
        return Err("managed Codex policy conflicts with gateway routing");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn has_macos_managed_config() -> bool {
    use core_foundation::{
        base::TCFType,
        string::{CFString, CFStringRef},
    };

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFPreferencesAppValueIsForced(key: CFStringRef, application: CFStringRef) -> u8;
    }
    let domain = CFString::new("com.openai.codex");
    let key = CFString::new("config_toml_base64");
    // SAFETY: both CFStrings remain alive for the call.
    unsafe {
        CFPreferencesAppValueIsForced(key.as_concrete_TypeRef(), domain.as_concrete_TypeRef()) != 0
    }
}

#[cfg(not(target_os = "macos"))]
fn has_macos_managed_config() -> bool {
    false
}

fn validate_codex_args(arguments: &[OsString]) -> Result<(), Error> {
    let error = "Codex argument conflicts with gateway routing";
    let mut arguments = arguments.iter().peekable();
    let mut root = true;
    let mut images = false;
    while let Some(arg) = arguments.next() {
        // Codex treats a single dash as the prompt or stdin, not an option.
        let arg = arg.to_string_lossy();
        if arg == "--" {
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            if root && !images {
                if matches!(
                    arg.as_ref(),
                    "cloud" | "app" | "app-server" | "remote-control" | "exec-server" | "queue"
                ) {
                    return Err(error);
                }
                root = !matches!(arg.as_ref(), "exec" | "e" | "review" | "resume" | "fork");
            }
            continue;
        }
        let (flag, value) = arg
            .split_once('=')
            .map_or((arg.as_ref(), None), |(flag, value)| (flag, Some(value)));
        images = root && value.is_none() && matches!(flag, "--image" | "-i");
        if flag == "--enable" {
            let feature = value.or_else(|| {
                arguments
                    .next_if(|arg| !arg.as_encoded_bytes().starts_with(b"-"))
                    .and_then(|arg| arg.to_str())
            });
            if matches!(
                feature,
                Some("tui_multi_backend" | "enable_request_compression")
            ) {
                return Err(error);
            }
            continue;
        }
        if flag.starts_with("-c")
            || flag.starts_with("-p")
            || matches!(
                flag,
                "--config"
                    | "--profile"
                    | "--ignore-user-config"
                    | "--remote"
                    | "--remote-auth-token-env"
                    | "--oss"
                    | "--local-provider"
                    | "--cloud"
            )
        {
            return Err(error);
        }
        if root
            && value.is_none()
            && matches!(
                flag,
                "-a" | "-C"
                    | "-m"
                    | "-s"
                    | "--add-dir"
                    | "--ask-for-approval"
                    | "--cd"
                    | "--disable"
                    | "--env"
                    | "--model"
                    | "--sandbox"
            )
        {
            arguments.next_if(|arg| !arg.as_encoded_bytes().starts_with(b"-"));
        }
    }
    Ok(())
}

fn exclude_loopback(child: &mut Command, name: &str, exclusions: Option<OsString>) {
    let mut exclusions = exclusions.unwrap_or_default();
    if !exclusions.is_empty() {
        exclusions.push(",");
    }
    exclusions.push("127.0.0.1");
    child.env(name, exclusions);
}

fn codex_profile(
    child: &mut Command,
    home: &Path,
    base: &str,
    auth: CodexAuth,
) -> Result<NamedTempFile, Error> {
    let mut file = tempfile::Builder::new()
        .prefix("strapd-")
        .suffix(".config.toml")
        .tempfile_in(home)
        .map_err(|_| "could not create private Codex profile")?;
    let auth = match auth {
        CodexAuth::Environment => "env_key = \"OPENAI_API_KEY\"",
        CodexAuth::SavedApiKey | CodexAuth::ChatGpt => "requires_openai_auth = true",
    };
    let base = serde_json::to_string(base).expect("URL serializes");
    write!(
        file,
        "[model_providers.strapd]\nname = \"openai\"\nwire_api = \"responses\"\n\
        supports_websockets = false\nbase_url = {base}\n{auth}\n"
    )
    .map_err(|_| "could not write private Codex profile")?;
    let profile = file
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".config.toml"))
        .ok_or("invalid Codex profile name")?;
    child.args([
        "--profile",
        profile,
        "--strict-config",
        "-c",
        "model_provider=\"strapd\"",
        "-c",
        "features.enable_request_compression=false",
        "-c",
        "features.tui_multi_backend=false",
    ]);
    Ok(file)
}

pub async fn main() -> ExitCode {
    let args = Args::parse();
    match execute(args.command).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("strapd-gateway: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn execute(action: Action) -> Result<ExitCode, Error> {
    match action {
        Action::Sessions { command } => {
            let directory = store::directory()?;
            match command {
                Sessions::Prune => println!("{}", store::prune(&directory)?),
                Sessions::Rm {
                    session,
                    project,
                    provider,
                } => {
                    let id = if let Some(project) = project {
                        let project = project
                            .canonicalize()
                            .map_err(|_| "project directory unavailable")?;
                        crate::registry::project_key(provider.provider(), &project)
                    } else {
                        crate::registry::session_key(
                            provider.provider(),
                            &session.ok_or("missing session identifier")?,
                        )
                    };
                    store::remove(&directory, &id)?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Action::Run {
            agent,
            without_session_id,
        } => {
            let (program, arguments) = agent.split_first().ok_or("missing agent")?;
            let agent = Agent::from_program(program)?;
            let mode = if without_session_id {
                let workdir = std::env::current_dir()
                    .and_then(|path| path.canonicalize())
                    .map_err(|_| "project directory unavailable")?;
                SessionMode::Project(project_key(agent.provider(), &workdir))
            } else {
                SessionMode::Header
            };
            harden()?;
            let codex_auth = match agent {
                Agent::Claude => None,
                Agent::Codex => {
                    validate_codex_args(arguments)?;
                    check_codex_policy(program).await?;
                    Some(CodexAuth::detect(program).await?)
                }
            };
            let api_key = codex_auth.is_some_and(|auth| auth != CodexAuth::ChatGpt);
            let (proxy, listener) = listen(agent, &agent.upstream(api_key), mode).await?;
            let base = proxy
                .base_url(&listener)
                .map_err(|_| "listener address unavailable")?;
            let mut child = Command::new(program);
            for (name, other) in [("NO_PROXY", "no_proxy"), ("no_proxy", "NO_PROXY")] {
                exclude_loopback(
                    &mut child,
                    name,
                    std::env::var_os(name).or_else(|| std::env::var_os(other)),
                );
            }
            let _profile = if let Some(auth) = codex_auth {
                let home = if let Some(home) =
                    std::env::var_os("CODEX_HOME").filter(|home| !home.is_empty())
                {
                    PathBuf::from(home)
                } else {
                    let home = std::env::home_dir()
                        .ok_or("Codex home directory unavailable")?
                        .join(".codex");
                    DirBuilder::new()
                        .recursive(true)
                        .mode(0o700)
                        .create(&home)
                        .map_err(|_| "Codex home directory unavailable")?;
                    home
                };
                Some(codex_profile(&mut child, &home, &base, auth)?)
            } else {
                child.env("ANTHROPIC_BASE_URL", &base);
                None
            };
            child
                .args(arguments)
                .stdin(Stdio::inherit())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .kill_on_drop(true);
            let _interrupt = signal(SignalKind::interrupt()).map_err(|_| "signal setup failed")?;
            let _quit = signal(SignalKind::quit()).map_err(|_| "signal setup failed")?;
            let mut term = signal(SignalKind::terminate()).map_err(|_| "signal setup failed")?;
            let mut child = child.spawn().map_err(|_| "agent launch failed")?;
            let (stop, shutdown) = oneshot::channel();
            let mut server = tokio::spawn(proxy.serve(listener, shutdown));
            let status = tokio::select! {
                status = child.wait() => status.map_err(|_| "agent wait failed")?,
                _ = term.recv() => {
                    if let Some(pid) = child.id() {
                        // SAFETY: pid identifies the child we just spawned.
                        unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
                    }
                    child.wait().await.map_err(|_| "agent wait failed")?
                }
                _ = &mut server => return Err("gateway listener stopped"),
            };
            let _ = stop.send(());
            server
                .await
                .map_err(|_| "gateway shutdown failed")?
                .map_err(|_| "gateway shutdown failed")?;
            use std::os::unix::process::ExitStatusExt;
            let code = status
                .code()
                .or_else(|| status.signal().map(|signal| 128 + signal))
                .unwrap_or(1);
            Ok(ExitCode::from(code as u8))
        }
        Action::Serve {
            provider,
            upstream,
            without_session_id,
        } => {
            let api_key = openai_api_key_set();
            harden()?;
            let target = upstream.unwrap_or_else(|| provider.upstream(api_key));
            let mode = if without_session_id {
                SessionMode::Process
            } else {
                SessionMode::Header
            };
            let (proxy, listener) = listen(provider, &target, mode).await?;
            let base = proxy
                .base_url(&listener)
                .map_err(|_| "listener address unavailable")?;
            let mut interrupt =
                signal(SignalKind::interrupt()).map_err(|_| "signal setup failed")?;
            let mut term = signal(SignalKind::terminate()).map_err(|_| "signal setup failed")?;
            let (stop, shutdown) = oneshot::channel();
            println!("{base}");
            let mut server = tokio::spawn(proxy.serve(listener, shutdown));
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = term.recv() => {}
                _ = &mut server => return Err("gateway listener stopped"),
            }
            let _ = stop.send(());
            server
                .await
                .map_err(|_| "gateway shutdown failed")?
                .map_err(|_| "gateway shutdown failed")?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

async fn listen(
    agent: Agent,
    upstream: &str,
    mode: SessionMode,
) -> Result<(Proxy, TcpListener), Error> {
    let store = if matches!(mode, SessionMode::Process) {
        None
    } else {
        persistent_store()
    };
    let registry = Registry::new(store, mode)?;
    let proxy = Proxy::new(agent.provider(), upstream, registry)?;
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|_| "loopback bind failed")?;
    Ok((proxy, listener))
}

fn persistent_store() -> Option<Store> {
    match store::directory().and_then(|directory| {
        let mut key = store::install_key()?;
        let store = Store::new(directory, &key);
        key.fill(0);
        store
    }) {
        Ok(store) => Some(store),
        Err(_) => {
            eprintln!("strapd-gateway: keystore unavailable, using in-memory session vaults");
            None
        }
    }
}

fn harden() -> Result<(), Error> {
    let limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: limit is a valid initialized rlimit for the duration of the call.
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &limit) } != 0 {
        return Err("could not disable core dumps");
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: PR_SET_DUMPABLE takes the integer value zero and no pointer.
        if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
            return Err("could not disable process dumps");
        }
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: limit is a valid writable rlimit and mlockall takes only flags.
        if unsafe { libc::getrlimit(libc::RLIMIT_MEMLOCK, &mut limit) } != 0
            || limit.rlim_cur < 512 * 1024 * 1024
            || unsafe { libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE) } != 0
        {
            eprintln!("strapd-gateway: vault memory could not be locked; use encrypted swap");
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/command.rs"]
mod tests;
