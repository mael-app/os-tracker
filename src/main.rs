use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::{env, fs, path::PathBuf, process, thread, time::Duration};

#[derive(Deserialize)]
struct Config {
    api_url: String,
    token: String,
    #[serde(default = "default_interval")]
    interval_secs: u64,
}

fn default_interval() -> u64 {
    120
}

#[derive(Serialize)]
struct Heartbeat<'a> {
    os: &'a str,
}

fn resolve_config_path() -> PathBuf {
    if let Ok(home) = env::var("HOME").or_else(|_| env::var("USERPROFILE")) {
        let xdg_config = PathBuf::from(&home).join(".config/os-tracker/config.toml");
        if xdg_config.exists() {
            return xdg_config;
        }
    }

    if let Some(project_dirs) = ProjectDirs::from("", "", "os-tracker") {
        let platform_config = project_dirs.config_dir().join("config.toml");
        if platform_config.exists() {
            return platform_config;
        }
    }

    if let Some(project_dirs) = ProjectDirs::from("", "", "os-tracker") {
        project_dirs.config_dir().join("config.toml")
    } else if let Ok(home) = env::var("HOME").or_else(|_| env::var("USERPROFILE")) {
        PathBuf::from(home).join(".config/os-tracker/config.toml")
    } else {
        PathBuf::from("config.toml")
    }
}

fn load_config() -> Config {
    if let (Ok(api_url), Ok(token)) = (env::var("OS_TRACKER_API_URL"), env::var("OS_TRACKER_TOKEN"))
    {
        let interval_secs = env::var("OS_TRACKER_INTERVAL")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(default_interval);

        return Config {
            api_url,
            token,
            interval_secs,
        };
    }

    let config_path = resolve_config_path();

    let content = fs::read_to_string(&config_path).unwrap_or_else(|err| {
        eprintln!(
            "Failed to read config file {}: {}",
            config_path.display(),
            err
        );
        eprintln!(
            "Create {} or set OS_TRACKER_API_URL and OS_TRACKER_TOKEN environment variables.",
            config_path.display()
        );
        process::exit(1);
    });

    toml::from_str(&content).unwrap_or_else(|err| {
        eprintln!("Failed to parse config file: {err}");
        process::exit(1);
    })
}

/// The `ID` field of /etc/os-release, lowercased. None anywhere it is absent,
/// which covers macOS, Windows and Linux systems without the file.
fn distro_id() -> Option<String> {
    parse_distro_id(&fs::read_to_string("/etc/os-release").ok()?)
}

fn parse_distro_id(os_release: &str) -> Option<String> {
    os_release.lines().find_map(|line| {
        let value = line.strip_prefix("ID=")?;
        Some(value.trim().trim_matches('"').to_ascii_lowercase())
    })
}

/// What the heartbeat reports. NixOS is singled out from the other Linux
/// distributions so the badge can show its own name and logo; everything else
/// keeps the plain platform name.
fn detect_os() -> &'static str {
    if env::consts::OS == "linux" && distro_id().as_deref() == Some("nixos") {
        return "nixos";
    }

    env::consts::OS
}

fn send_heartbeat(config: &Config) -> Result<(), Box<dyn std::error::Error>> {
    let os = detect_os();
    let payload = Heartbeat { os };

    let url = format!("{}/heartbeat", config.api_url.trim_end_matches('/'));
    let response = ureq::post(&url)
        .header("Authorization", &format!("Bearer {}", config.token))
        .header("Content-Type", "application/json")
        .send_json(&payload)?;

    log::info!("Heartbeat sent: os={}, status={}", os, response.status());
    Ok(())
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .target(env_logger::Target::Stdout)
        .init();

    let args: Vec<String> = env::args().collect();
    if args.len() > 1 && (args[1] == "--version" || args[1] == "-v") {
        println!("os-tracker {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let config = load_config();

    log::info!(
        "os-tracker started (os={}, interval={}s)",
        detect_os(),
        config.interval_secs
    );

    loop {
        if let Err(err) = send_heartbeat(&config) {
            log::error!("Failed to send heartbeat: {err}");
        }
        thread::sleep(Duration::from_secs(config.interval_secs));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
    };

    #[test]
    fn distro_id_reads_the_id_field_only() {
        let nixos = "NAME=NixOS\nVERSION_ID=\"26.11\"\nID=nixos\nID_LIKE=other\n";
        assert_eq!(parse_distro_id(nixos).as_deref(), Some("nixos"));
        assert_eq!(
            parse_distro_id("ID=\"Fedora\"\n").as_deref(),
            Some("fedora")
        );
        assert_eq!(parse_distro_id("NAME=Foo\nID_LIKE=debian\n"), None);
    }

    #[test]
    fn config_interval_is_optional() {
        let config: Config = toml::from_str("api_url = \"https://x\"\ntoken = \"t\"").unwrap();
        assert_eq!(config.interval_secs, 120);

        let config: Config =
            toml::from_str("api_url = \"https://x\"\ntoken = \"t\"\ninterval_secs = 5").unwrap();
        assert_eq!(config.interval_secs, 5);
    }

    #[test]
    fn config_requires_a_token() {
        assert!(toml::from_str::<Config>("api_url = \"https://x\"").is_err());
    }

    #[test]
    fn example_config_is_valid() {
        toml::from_str::<Config>(include_str!("../config.example.toml")).unwrap();
    }

    /// Answers one request with `status`, and returns the result of the
    /// heartbeat with the request's head and body.
    fn heartbeat_against(status: &'static str) -> (bool, String, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let config = Config {
            // The trailing slash must not end up doubled in the request path.
            api_url: format!("http://{}/", listener.local_addr().unwrap()),
            token: "secret".into(),
            interval_secs: 1,
        };

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut head).unwrap(), 0);
            }
            let head = head.to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            (head, String::from_utf8(body).unwrap())
        });

        let ok = send_heartbeat(&config).is_ok();
        let (head, body) = server.join().unwrap();
        (ok, head, body)
    }

    #[test]
    fn heartbeat_sends_the_os_with_the_token() {
        let (ok, head, body) = heartbeat_against("200 OK");
        assert!(ok);
        assert!(head.starts_with("post /heartbeat http/1.1\r\n"), "{head}");
        assert!(head.contains("authorization: bearer secret\r\n"), "{head}");
        let body: String = body.split_whitespace().collect();
        assert_eq!(body, format!("{{\"os\":\"{}\"}}", detect_os()));
    }

    #[test]
    fn heartbeat_reports_a_rejected_token() {
        let (ok, ..) = heartbeat_against("401 Unauthorized");
        assert!(!ok);
    }
}
