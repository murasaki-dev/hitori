use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub library_dir: PathBuf,
    pub bind: String,
    pub public_url: Option<String>,
    pub auth_setup_code: Option<String>,
    pub auth_secure_cookie: bool,
    pub mediabridge_url: Option<String>,
    pub mediabridge_name: String,
    pub cast_hosts: String,
    pub cast_python: String,
    pub cast_script: String,
    pub romaji_python: String,
    pub obscura_bin: String,
    pub ytdlp_bin: String,
    pub spotdl_bin: String,
    pub ffmpeg_bin: String,
    pub spotify_client_id: Option<String>,
    pub spotify_client_secret: Option<String>,
    pub smb_host: Option<String>,
    pub smb_port: u16,
    pub smb_share: Option<String>,
    pub smb_path: String,
    pub smb_username: String,
    pub smb_password: String,
    pub smb_domain: String,
    pub smb_guest: bool,
}

fn env_opt(key: &str) -> Option<String> {
    std::env::var(key).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn default_romaji_python() -> String {
    let packaged = "/opt/hitori-tools/bin/python3";
    if std::path::Path::new(packaged).exists() {
        packaged.into()
    } else {
        "python3".into()
    }
}

impl Config {
    pub fn from_env() -> Self {
        let data_dir = match env_opt("HITORI_DATA") {
            Some(v) => PathBuf::from(v),
            None => {
                let docker = PathBuf::from("/data");
                if docker.is_dir() {
                    docker
                } else {
                    PathBuf::from("./hitori-data")
                }
            }
        };
        let public_url = env_opt("HITORI_PUBLIC_URL").map(|u| u.trim_end_matches('/').to_string());
        let auth_secure_cookie = matches!(env_opt("HITORI_SECURE_COOKIE").as_deref(), Some("1" | "true"))
            || public_url.as_deref().is_some_and(|url| url.starts_with("https://"));
        Self {
            data_dir,
            library_dir: PathBuf::from(env_opt("HITORI_LIBRARY").unwrap_or_else(|| "/music".into())),
            bind: env_opt("HITORI_BIND").unwrap_or_else(|| "0.0.0.0:8100".into()),
            public_url,
            auth_setup_code: env_opt("HITORI_SETUP_CODE"),
            auth_secure_cookie,
            mediabridge_url: env_opt("HITORI_MEDIABRIDGE_URL"),
            mediabridge_name: env_opt("HITORI_MEDIABRIDGE_NAME").unwrap_or_else(|| "MediaBridge".into()),
            cast_hosts: env_opt("HITORI_CAST_HOSTS").unwrap_or_default(),
            cast_python: env_opt("HITORI_CAST_PYTHON")
                .unwrap_or_else(|| "/opt/hitori-cast/bin/python".into()),
            cast_script: env_opt("HITORI_CAST_SCRIPT")
                .unwrap_or_else(|| "/opt/hitori-cast/cast.py".into()),
            romaji_python: env_opt("HITORI_ROMAJI_PYTHON").unwrap_or_else(default_romaji_python),
            obscura_bin: env_opt("HITORI_OBSCURA").unwrap_or_else(|| "obscura".into()),
            ytdlp_bin: env_opt("HITORI_YTDLP").unwrap_or_else(|| "yt-dlp".into()),
            spotdl_bin: env_opt("HITORI_SPOTDL").unwrap_or_else(|| "spotdl".into()),
            ffmpeg_bin: env_opt("HITORI_FFMPEG").unwrap_or_else(|| "ffmpeg".into()),
            spotify_client_id: env_opt("HITORI_SPOTIFY_CLIENT_ID"),
            spotify_client_secret: env_opt("HITORI_SPOTIFY_CLIENT_SECRET"),
            smb_host: env_opt("HITORI_SMB_HOST"),
            smb_port: env_opt("HITORI_SMB_PORT").and_then(|p| p.parse().ok()).unwrap_or(445),
            smb_share: env_opt("HITORI_SMB_SHARE"),
            smb_path: env_opt("HITORI_SMB_PATH").unwrap_or_default(),
            smb_username: env_opt("HITORI_SMB_USERNAME").unwrap_or_default(),
            smb_password: std::env::var("HITORI_SMB_PASSWORD").unwrap_or_default(),
            smb_domain: env_opt("HITORI_SMB_DOMAIN").unwrap_or_default(),
            smb_guest: env_opt("HITORI_SMB_GUEST")
                .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
                .unwrap_or(false),
        }
    }

    pub fn for_paths(data_dir: PathBuf, library_dir: PathBuf) -> Self {
        Self {
            data_dir,
            library_dir,
            bind: "127.0.0.1:0".into(),
            public_url: None,
            auth_setup_code: None,
            auth_secure_cookie: false,
            mediabridge_url: None,
            mediabridge_name: "MediaBridge".into(),
            cast_hosts: String::new(),
            cast_python: "/nonexistent/python".into(),
            cast_script: "/nonexistent/cast.py".into(),
            romaji_python: default_romaji_python(),
            obscura_bin: "obscura".into(),
            ytdlp_bin: "yt-dlp".into(),
            spotdl_bin: "spotdl".into(),
            ffmpeg_bin: "ffmpeg".into(),
            spotify_client_id: None,
            spotify_client_secret: None,
            smb_host: None,
            smb_port: 445,
            smb_share: None,
            smb_path: String::new(),
            smb_username: String::new(),
            smb_password: String::new(),
            smb_domain: String::new(),
            smb_guest: false,
        }
    }

    pub fn artwork_dir(&self) -> PathBuf {
        self.data_dir.join("artwork")
    }
    pub fn uploads_dir(&self) -> PathBuf {
        self.data_dir.join("uploads")
    }
    pub fn downloads_staging_dir(&self) -> PathBuf {
        self.data_dir.join("downloads")
    }
    pub fn smb_tmp_dir(&self) -> PathBuf {
        self.data_dir.join("smb-tmp")
    }
    pub fn obscura_tmp_dir(&self) -> PathBuf {
        self.data_dir.join("obscura-tmp")
    }
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("hitori.db")
    }
    pub fn youtube_cookies_path(&self) -> PathBuf {
        self.data_dir.join("youtube-cookies.txt")
    }
    pub fn spotify_cookies_path(&self) -> PathBuf {
        self.data_dir.join("spotify-cookies.json")
    }
    pub fn cookie_token_path(&self) -> PathBuf {
        self.data_dir.join("download-cookie-token.txt")
    }
}
