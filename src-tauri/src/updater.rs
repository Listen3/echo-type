use anyhow::{anyhow, Context, Result};
use futures_util::StreamExt;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

pub const GITHUB_REPO: &str = "Listen3/echo-type";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const LATEST_RELEASE_API: &str = "https://api.github.com/repos/Listen3/echo-type/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/Listen3/echo-type/releases/latest";

const ALLOWED_DOWNLOAD_PREFIX: &str = "https://github.com/Listen3/echo-type/releases/download/";
const ALLOWED_REPO_URL_PREFIX: &str = "https://github.com/Listen3/echo-type";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_url: String,
    pub release_notes: String,
    pub published_at: Option<String>,
    pub asset_name: Option<String>,
    pub download_url: Option<String>,
    pub asset_size: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgressEvent {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
    pub stage: String,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

fn parse_semver(raw: &str) -> ((u64, u64, u64), Option<String>) {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let without_build = trimmed.split('+').next().unwrap_or("");
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p.to_string())),
        _ => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    ((major, minor, patch), pre)
}

pub fn compare_semver(a: &str, b: &str) -> Ordering {
    let (core_a, pre_a) = parse_semver(a);
    let (core_b, pre_b) = parse_semver(b);
    match core_a.cmp(&core_b) {
        Ordering::Equal => match (pre_a, pre_b) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(pa), Some(pb)) => pa.cmp(&pb),
        },
        other => other,
    }
}

#[cfg(any(target_os = "windows", test))]
fn select_windows_installer_asset(assets: &[GitHubAsset]) -> Option<&GitHubAsset> {
    let lower_name = |a: &&GitHubAsset| a.name.to_ascii_lowercase();
    assets
        .iter()
        .find(|a| {
            let n = lower_name(a);
            n.ends_with("-setup.exe") && (n.contains("x64") || n.contains("x86_64"))
        })
        .or_else(|| {
            assets
                .iter()
                .find(|a| lower_name(a).ends_with("-setup.exe"))
        })
        .or_else(|| assets.iter().find(|a| lower_name(a).ends_with(".exe")))
        .or_else(|| assets.iter().find(|a| lower_name(a).ends_with(".msi")))
}

#[cfg(any(target_os = "macos", test))]
fn select_macos_installer_asset<'a>(assets: &'a [GitHubAsset], arch: &str) -> Option<&'a GitHubAsset> {
    let matches_arch = |name: &str, arch: &str| match arch {
        "aarch64" => name.ends_with("_aarch64") || name.ends_with("_arm64")
            || name.ends_with("-aarch64") || name.ends_with("-arm64"),
        "x86_64" => name.ends_with("_x64") || name.ends_with("_x86_64")
            || name.ends_with("-x64") || name.ends_with("-x86_64"),
        _ => false,
    };
    let dmgs = assets.iter().filter_map(|asset| {
        let name = asset.name.to_ascii_lowercase();
        Some((asset, name.strip_suffix(".dmg")?.to_string()))
    });
    dmgs.clone()
        .find(|(_, name)| matches_arch(name, arch))
        .or_else(|| dmgs.clone().find(|(_, name)| name.ends_with("_universal") || name.ends_with("-universal")))
        .map(|(asset, _)| asset)
}

fn sanitize_installer_filename(asset_name: &str, extensions: &[&str]) -> Result<String> {
    let trimmed = asset_name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return Err(anyhow!("无效的安装包文件名：{}", asset_name));
    }
    let file_name = Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| *s == trimmed)
        .ok_or_else(|| anyhow!("无效的安装包文件名：{}", asset_name))?;
    let lower = file_name.to_ascii_lowercase();
    if !extensions.iter().any(|extension| lower.ends_with(extension)) {
        return Err(anyhow!("当前平台仅支持 {} 安装包", extensions.join(" 或 ")));
    }
    Ok(file_name.to_string())
}

fn validate_download_url(download_url: &str) -> Result<()> {
    if !download_url.starts_with(ALLOWED_DOWNLOAD_PREFIX) {
        return Err(anyhow!("不支持的更新下载地址，仅允许从官方 GitHub Release 下载"));
    }
    Ok(())
}

pub async fn check_latest_release() -> Result<UpdateInfo> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .context("无法初始化 HTTP 客户端")?;

    let resp = client
        .get(LATEST_RELEASE_API)
        .header("User-Agent", format!("EchoType/{}", CURRENT_VERSION))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("连接 GitHub Releases 失败，请检查网络或代理设置")?;

    let status = resp.status();
    if !status.is_success() {
        return match status {
            StatusCode::NOT_FOUND => Err(anyhow!("仓库暂未发布任何 Release 版本")),
            StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(anyhow!(
                "GitHub API 请求频率受限，请稍后再试或直接前往 Releases 页面查看"
            )),
            _ => Err(anyhow!("检查更新失败（HTTP {}）", status.as_u16())),
        };
    }

    let release: GitHubRelease = resp.json().await.context("解析 GitHub Release 响应失败")?;
    let latest_version = release.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    let has_update = compare_semver(&latest_version, CURRENT_VERSION) == Ordering::Greater;
    #[cfg(target_os = "windows")]
    let selected_asset = select_windows_installer_asset(&release.assets);
    #[cfg(target_os = "macos")]
    let selected_asset = select_macos_installer_asset(&release.assets, std::env::consts::ARCH);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let selected_asset: Option<&GitHubAsset> = None;

    Ok(UpdateInfo {
        current_version: CURRENT_VERSION.to_string(),
        latest_version,
        has_update,
        release_url: if release.html_url.trim().is_empty() {
            RELEASES_PAGE_URL.to_string()
        } else {
            release.html_url
        },
        release_notes: release.body.unwrap_or_default().trim().to_string(),
        published_at: release.published_at,
        asset_name: selected_asset.map(|a| a.name.clone()),
        download_url: selected_asset.map(|a| a.browser_download_url.clone()),
        asset_size: selected_asset.map(|a| a.size),
    })
}

pub async fn download_and_install_update(
    app: &AppHandle,
    download_url: &str,
    asset_name: &str,
) -> Result<()> {
    validate_download_url(download_url)?;
    let extensions: &[&str] = if cfg!(target_os = "macos") {
        &[".dmg"]
    } else {
        &[".exe", ".msi"]
    };
    let safe_name = sanitize_installer_filename(asset_name, extensions)?;

    let updates_dir: PathBuf = std::env::temp_dir().join("echotype-updates");
    tokio::fs::create_dir_all(&updates_dir)
        .await
        .context("无法创建临时更新目录")?;
    let part_path = updates_dir.join(format!("{}.part", safe_name));
    let final_path = updates_dir.join(&safe_name);

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
        .context("无法初始化下载客户端")?;

    let resp = client
        .get(download_url)
        .header("User-Agent", format!("EchoType/{}", CURRENT_VERSION))
        .send()
        .await
        .context("下载更新包失败，请检查网络连接")?;

    let status = resp.status();
    if !status.is_success() {
        return Err(anyhow!("下载更新包失败（HTTP {}）", status.as_u16()));
    }

    let total_bytes = resp.content_length();
    let mut downloaded_bytes: u64 = 0;

    let _ = app.emit(
        "update:download-progress",
        UpdateProgressEvent {
            downloaded_bytes: 0,
            total_bytes,
            percent: total_bytes.map(|_| 0),
            stage: "downloading".to_string(),
        },
    );

    let mut file = tokio::fs::File::create(&part_path)
        .await
        .context("无法创建更新安装包文件")?;
    let mut stream = resp.bytes_stream();
    let mut last_emit = Instant::now();

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.context("读取更新数据流失败")?;
        file.write_all(&chunk)
            .await
            .context("写入更新安装包失败")?;
        downloaded_bytes += chunk.len() as u64;

        let is_done = total_bytes.is_some_and(|t| downloaded_bytes >= t);
        if is_done || last_emit.elapsed() >= Duration::from_millis(100) {
            last_emit = Instant::now();
            let percent = total_bytes.and_then(|t| {
                if t > 0 {
                    Some(((downloaded_bytes.saturating_mul(100) / t).min(100)) as u8)
                } else {
                    None
                }
            });
            let _ = app.emit(
                "update:download-progress",
                UpdateProgressEvent {
                    downloaded_bytes,
                    total_bytes,
                    percent,
                    stage: "downloading".to_string(),
                },
            );
        }
    }

    file.flush().await.context("刷新更新安装包缓存失败")?;
    drop(file);

    if tokio::fs::try_exists(&final_path).await.unwrap_or(false) {
        let _ = tokio::fs::remove_file(&final_path).await;
    }
    tokio::fs::rename(&part_path, &final_path)
        .await
        .context("重命名更新安装包失败")?;

    let _ = app.emit(
        "update:download-progress",
        UpdateProgressEvent {
            downloaded_bytes,
            total_bytes: total_bytes.or(Some(downloaded_bytes)),
            percent: Some(100),
            stage: "launching".to_string(),
        },
    );

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new(&final_path)
            .spawn()
            .context("无法启动新版安装程序")?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        app.exit(0);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        let status = tokio::process::Command::new("/usr/bin/open")
            .arg(&final_path)
            .status()
            .await
            .context("无法打开新版 DMG")?;
        if !status.success() {
            return Err(anyhow!("无法打开新版 DMG：{status}"));
        }
        // Release the installed app so Finder can replace it.
        app.exit(0);
        Ok(())
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = final_path;
        Err(anyhow!(
            "当前平台不支持自动启动安装程序，请前往 GitHub Releases 页面手动下载"
        ))
    }
}

pub fn open_release_page(url: Option<&str>) -> Result<()> {
    let target = url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .unwrap_or(RELEASES_PAGE_URL);
    if !target.starts_with(ALLOWED_REPO_URL_PREFIX) {
        return Err(anyhow!("仅允许打开 EchoType 官方 GitHub Release 页面"));
    }

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", target])
            .spawn()
            .context("无法打开默认浏览器")?;
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(target)
            .spawn()
            .context("无法打开默认浏览器")?;
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(target)
            .spawn()
            .context("无法打开默认浏览器")?;
        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_tags_and_prereleases() {
        assert_eq!(compare_semver("v0.2.0", "0.1.0"), Ordering::Greater);
        assert_eq!(compare_semver("V0.10.0", "0.2.9"), Ordering::Greater);
        assert_eq!(compare_semver("0.1.0", "v0.1.0"), Ordering::Equal);
        assert_eq!(compare_semver("0.1.0", "0.2.0"), Ordering::Less);
        assert_eq!(compare_semver("0.2.0", "0.2.0-beta.1"), Ordering::Greater);
        assert_eq!(
            compare_semver("0.2.0-alpha.1", "0.2.0-beta.1"),
            Ordering::Less
        );
    }

    #[test]
    fn selects_x64_nsis_installer_first() {
        let assets = vec![
            GitHubAsset {
                name: "SHA256SUMS.txt".to_string(),
                browser_download_url: "https://example.com/SHA256SUMS.txt".to_string(),
                size: 128,
            },
            GitHubAsset {
                name: "EchoType_0.2.0_x64_en-US.msi".to_string(),
                browser_download_url: "https://example.com/app.msi".to_string(),
                size: 1000,
            },
            GitHubAsset {
                name: "EchoType_0.2.0_x64-setup.exe".to_string(),
                browser_download_url: "https://example.com/setup.exe".to_string(),
                size: 4000,
            },
        ];
        let picked = select_windows_installer_asset(&assets).expect("asset picked");
        assert_eq!(picked.name, "EchoType_0.2.0_x64-setup.exe");
    }

    #[test]
    fn macos_prefers_matching_dmg_with_universal_fallback() {
        let assets = ["EchoType_0.2.0_universal.dmg", "EchoType_0.2.0_aarch64.dmg",
            "EchoType_0.2.0_x64.dmg", "EchoType_0.2.0_x64-setup.exe"]
            .map(|name| GitHubAsset { name: name.to_string(), browser_download_url: String::new(), size: 0 });
        assert_eq!(select_macos_installer_asset(&assets, "aarch64").unwrap().name, assets[1].name);
        assert_eq!(select_macos_installer_asset(&assets, "x86_64").unwrap().name, assets[2].name);
        assert_eq!(select_macos_installer_asset(&assets[..2], "x86_64").unwrap().name, assets[0].name);
        assert!(select_macos_installer_asset(&assets[1..2], "x86_64").is_none());
        assert!(sanitize_installer_filename(&assets[0].name, &[".dmg"]).is_ok());
        assert!(sanitize_installer_filename(&assets[3].name, &[".dmg"]).is_err());
    }

    #[test]
    fn rejects_path_traversal_and_untrusted_urls() {
        assert!(sanitize_installer_filename("../evil.exe", &[".exe", ".msi"]).is_err());
        assert!(sanitize_installer_filename("dir/EchoType-setup.exe", &[".exe", ".msi"]).is_err());
        assert!(sanitize_installer_filename("readme.txt", &[".exe", ".msi"]).is_err());
        assert_eq!(
            sanitize_installer_filename("EchoType_0.2.0_x64-setup.exe", &[".exe", ".msi"]).unwrap(),
            "EchoType_0.2.0_x64-setup.exe"
        );

        assert!(validate_download_url(
            "https://github.com/Listen3/echo-type/releases/download/v0.2.0/EchoType_0.2.0_x64-setup.exe"
        )
        .is_ok());
        assert!(validate_download_url("https://evil.example.com/setup.exe").is_err());
    }
}
