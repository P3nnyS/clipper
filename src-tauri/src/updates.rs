use serde::Serialize;

pub const GITHUB_API_HOST: &str = "api.github.com";
pub const GITHUB_LATEST_RELEASE_PATH: &str = "/repos/P3nnyS/clipper/releases/latest";
pub const ALLOWED_RELEASE_URL_PREFIX: &str = "https://github.com/P3nnyS/clipper/releases/";
pub const REQUEST_TIMEOUT_MS: i32 = 10_000;
const MAX_RESPONSE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: Option<String>,
    pub published_at: Option<String>,
    pub release_name: Option<String>,
}

/// Parses a semantic version string (optional leading `v`/`V` and optional `+build` metadata).
/// Returns `(major, minor, patch, is_prerelease)`.
pub fn parse_semver_parts(raw: &str) -> Option<(u64, u64, u64, bool)> {
    let trimmed = raw.trim();
    let without_prefix = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    if without_prefix.is_empty() {
        return None;
    }

    // Drop optional +build metadata before checking prerelease suffix.
    let without_build = without_prefix
        .split('+')
        .next()
        .unwrap_or(without_prefix);

    let (core, is_prerelease) = match without_build.split_once('-') {
        Some((c, pre)) => {
            if pre.is_empty() {
                return None;
            }
            (c, true)
        }
        None => (without_build, false),
    };

    let mut parts = core.split('.');
    let major = parse_numeric_part(parts.next()?)?;
    let minor = parse_numeric_part(parts.next()?)?;
    let patch = parse_numeric_part(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }

    Some((major, minor, patch, is_prerelease))
}

fn parse_numeric_part(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse::<u64>().ok()
}

/// Returns `true` only when `latest` is a strictly newer stable semantic version than `current`.
/// Prerelease `latest` versions (e.g. `1.0.0-beta.1`) are never offered as updates.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let Some((cur_maj, cur_min, cur_pat, cur_pre)) = parse_semver_parts(current) else {
        return false;
    };
    let Some((lat_maj, lat_min, lat_pat, lat_pre)) = parse_semver_parts(latest) else {
        return false;
    };
    if lat_pre {
        return false;
    }
    let cur = (cur_maj, cur_min, cur_pat);
    let lat = (lat_maj, lat_min, lat_pat);
    lat > cur || (lat == cur && cur_pre)
}

/// Validates that a release URL points strictly to the official Clipper GitHub Releases path.
pub fn validate_release_url(raw: &str) -> Result<String, String> {
    if raw
        .chars()
        .any(|c| c.is_control())
    {
        return Err("Release URL contains invalid characters.".to_string());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Release URL is missing.".to_string());
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c == '\\')
    {
        return Err("Release URL contains invalid characters.".to_string());
    }
    if !trimmed.starts_with(ALLOWED_RELEASE_URL_PREFIX) {
        return Err("Release URL does not match the official Clipper GitHub Releases page.".to_string());
    }
    Ok(trimmed.to_string())
}

fn normalize_display_version(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
        .to_string()
}

/// Parses a GitHub Releases `/latest` JSON payload into a validated `UpdateCheckResult`.
pub fn parse_latest_release_json(
    body: &str,
    current_version: &str,
) -> Result<UpdateCheckResult, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|err| format!("Invalid update response JSON: {err}"))?;

    let draft = value
        .get("draft")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let prerelease = value
        .get("prerelease")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let tag_name = value
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Update response is missing tag_name.".to_string())?;

    let raw_html_url = value
        .get("html_url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Update response is missing html_url.".to_string())?;
    let validated_url = validate_release_url(raw_html_url)?;

    let current_clean = normalize_display_version(current_version);
    let latest_clean = normalize_display_version(tag_name);
    let update_available = !draft && !prerelease && is_newer_version(&current_clean, tag_name);

    let published_at = value
        .get("published_at")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let release_name = value
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    Ok(UpdateCheckResult {
        current_version: current_clean,
        latest_version: latest_clean,
        update_available,
        release_url: if update_available {
            Some(validated_url)
        } else {
            None
        },
        published_at,
        release_name,
    })
}

/// Performs a single read-only, unauthenticated GET request to the public GitHub Releases API.
/// Zero API keys, zero tokens, zero cookies, zero telemetry. Never downloads or runs binaries.
pub fn check_for_updates(current_version: &str) -> Result<UpdateCheckResult, String> {
    let user_agent = format!("Clipper/{}", normalize_display_version(current_version));
    let body = fetch_latest_release_body(&user_agent)?;
    parse_latest_release_json(&body, current_version)
}

/// Opens a validated official Clipper GitHub Releases URL in the user's default browser.
pub fn open_release_url(url: &str) -> Result<(), String> {
    let validated = validate_release_url(url)?;
    #[cfg(windows)]
    {
        winhttp_client::open_url_in_browser(&validated)
    }
    #[cfg(not(windows))]
    {
        let _ = validated;
        Err("Opening release URLs is only supported on Windows.".to_string())
    }
}

#[cfg(windows)]
fn fetch_latest_release_body(user_agent: &str) -> Result<String, String> {
    winhttp_client::get_https_json(
        GITHUB_API_HOST,
        GITHUB_LATEST_RELEASE_PATH,
        user_agent,
        REQUEST_TIMEOUT_MS,
        MAX_RESPONSE_BYTES,
    )
}

#[cfg(not(windows))]
fn fetch_latest_release_body(_user_agent: &str) -> Result<String, String> {
    Err("Update checking is only supported on Windows.".to_string())
}

#[cfg(windows)]
mod winhttp_client {
    use core::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    type HInternet = *mut c_void;

    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const INTERNET_DEFAULT_HTTPS_PORT: u16 = 443;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_ADDREQ_FLAG_ADD: u32 = 0x2000_0000;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const WINHTTP_OPTION_DISABLE_FEATURE: u32 = 63;
    const WINHTTP_DISABLE_COOKIES: u32 = 0x0000_0001;
    const WINHTTP_DISABLE_REDIRECTS: u32 = 0x0000_0002;

    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpOpen(
            psz_agent_w: *const u16,
            dw_access_type: u32,
            psz_proxy_w: *const u16,
            psz_proxy_bypass_w: *const u16,
            dw_flags: u32,
        ) -> HInternet;
        fn WinHttpSetTimeouts(
            h_internet: HInternet,
            n_resolve_timeout: i32,
            n_connect_timeout: i32,
            n_send_timeout: i32,
            n_receive_timeout: i32,
        ) -> i32;
        fn WinHttpConnect(
            h_session: HInternet,
            pswz_server_name: *const u16,
            n_server_port: u16,
            dw_reserved: u32,
        ) -> HInternet;
        fn WinHttpOpenRequest(
            h_connect: HInternet,
            pwsz_verb: *const u16,
            pwsz_object_name: *const u16,
            pwsz_version: *const u16,
            pwsz_referrer: *const u16,
            ppwsz_accept_types: *const *const u16,
            dw_flags: u32,
        ) -> HInternet;
        fn WinHttpSetOption(
            h_internet: HInternet,
            dw_option: u32,
            lp_buffer: *const c_void,
            dw_buffer_length: u32,
        ) -> i32;
        fn WinHttpAddRequestHeaders(
            h_request: HInternet,
            lpsz_headers: *const u16,
            dw_headers_length: u32,
            dw_modifiers: u32,
        ) -> i32;
        fn WinHttpSendRequest(
            h_request: HInternet,
            lpsz_headers: *const u16,
            dw_headers_length: u32,
            lp_optional: *const c_void,
            dw_optional_length: u32,
            dw_total_length: u32,
            dw_context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(h_request: HInternet, lp_reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            h_request: HInternet,
            dw_info_level: u32,
            pwsz_name: *const u16,
            lp_buffer: *mut c_void,
            lpdw_buffer_length: *mut u32,
            lpdw_index: *mut u32,
        ) -> i32;
        fn WinHttpReadData(
            h_file: HInternet,
            lp_buffer: *mut c_void,
            dw_number_of_bytes_to_read: u32,
            lpdw_number_of_bytes_read: *mut u32,
        ) -> i32;
        fn WinHttpCloseHandle(h_internet: HInternet) -> i32;
    }

    struct HttpHandle(HInternet);

    impl Drop for HttpHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn last_os_err(context: &str) -> String {
        let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        format!("{context} (WinHTTP error {code}).")
    }

    pub fn get_https_json(
        host: &str,
        path: &str,
        user_agent: &str,
        timeout_ms: i32,
        max_bytes: usize,
    ) -> Result<String, String> {
        let agent_w = to_wide(user_agent);
        let host_w = to_wide(host);
        let verb_w = to_wide("GET");
        let path_w = to_wide(path);
        let headers_w = to_wide(
            "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n",
        );

        unsafe {
            let session = HttpHandle(WinHttpOpen(
                agent_w.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                core::ptr::null(),
                core::ptr::null(),
                0,
            ));
            if session.0.is_null() {
                return Err(last_os_err("Failed to initialize network session"));
            }

            let _ = WinHttpSetTimeouts(session.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms);

            let connect = HttpHandle(WinHttpConnect(
                session.0,
                host_w.as_ptr(),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            ));
            if connect.0.is_null() {
                return Err(last_os_err("Failed to connect to GitHub API"));
            }

            let request = HttpHandle(WinHttpOpenRequest(
                connect.0,
                verb_w.as_ptr(),
                path_w.as_ptr(),
                core::ptr::null(),
                core::ptr::null(),
                core::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ));
            if request.0.is_null() {
                return Err(last_os_err("Failed to create HTTPS request"));
            }

            // Hard-disable cookies and automatic redirects at the WinHTTP layer.
            let disable_flags: u32 = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS;
            let _ = WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&disable_flags as *const u32).cast::<c_void>(),
                core::mem::size_of::<u32>() as u32,
            );

            let _ = WinHttpAddRequestHeaders(
                request.0,
                headers_w.as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD,
            );

            if WinHttpSendRequest(
                request.0,
                core::ptr::null(),
                0,
                core::ptr::null(),
                0,
                0,
                0,
            ) == 0
            {
                return Err(last_os_err("Failed to reach GitHub Releases API"));
            }

            if WinHttpReceiveResponse(request.0, core::ptr::null_mut()) == 0 {
                return Err(last_os_err("No response from GitHub Releases API"));
            }

            let mut status_code: u32 = 0;
            let mut status_len: u32 = core::mem::size_of::<u32>() as u32;
            if WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                core::ptr::null(),
                (&mut status_code as *mut u32).cast::<c_void>(),
                &mut status_len,
                core::ptr::null_mut(),
            ) == 0
            {
                return Err(last_os_err("Failed to read HTTP status code"));
            }

            match status_code {
                200 => {}
                404 => return Err("No published release was found on GitHub yet.".to_string()),
                403 | 429 => {
                    return Err("GitHub API rate limit reached. Please try again later.".to_string())
                }
                code => return Err(format!("GitHub API returned unexpected HTTP status {code}.")),
            }

            let mut body: Vec<u8> = Vec::with_capacity(4096);
            let mut chunk = [0u8; 4096];
            loop {
                let mut bytes_read: u32 = 0;
                if WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr().cast::<c_void>(),
                    chunk.len() as u32,
                    &mut bytes_read,
                ) == 0
                {
                    return Err(last_os_err("Failed while reading update response"));
                }
                if bytes_read == 0 {
                    break;
                }
                if body.len().saturating_add(bytes_read as usize) > max_bytes {
                    return Err("Update response exceeded the maximum allowed size.".to_string());
                }
                body.extend_from_slice(&chunk[..bytes_read as usize]);
            }

            String::from_utf8(body)
                .map_err(|err| format!("Update response was not valid UTF-8: {err}"))
        }
    }

    pub fn open_url_in_browser(url: &str) -> Result<(), String> {
        let verb = to_wide("open");
        let target = to_wide(url);
        let result = unsafe {
            ShellExecuteW(
                None,
                PCWSTR(verb.as_ptr()),
                PCWSTR(target.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        if (result.0 as isize) > 32 {
            Ok(())
        } else {
            Err("Failed to open the release page in the default browser.".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_and_guards_against_prereleases() {
        assert!(is_newer_version("0.4.0", "1.0.0"));
        assert!(is_newer_version("v0.4.0", "v0.5.0"));
        assert!(is_newer_version("0.4.0", "0.4.1"));
        assert!(is_newer_version("0.4.0", "1.0.0+build.12"));
        assert!(is_newer_version("1.0.0-beta.1", "1.0.0"));

        assert!(!is_newer_version("0.4.0", "0.4.0"));
        assert!(!is_newer_version("1.0.0", "v0.4.0"));
        assert!(!is_newer_version("0.4.0", "1.0.0-beta.1"));
        assert!(!is_newer_version("0.4.0", "v1.0.0-rc.2"));
        assert!(!is_newer_version("invalid", "1.0.0"));
        assert!(!is_newer_version("0.4.0", "1.0"));
        assert!(!is_newer_version("0.4.0", "1.0.0.0"));
    }

    #[test]
    fn validates_strict_official_release_url_prefix() {
        assert!(validate_release_url(
            "https://github.com/P3nnyS/clipper/releases/tag/v1.0.0"
        )
        .is_ok());
        assert!(validate_release_url(
            "https://github.com/P3nnyS/clipper/releases/latest"
        )
        .is_ok());

        // Reject spoofed hosts, HTTP downgrade, other repos, executables, whitespace/control chars.
        assert!(validate_release_url("http://github.com/P3nnyS/clipper/releases/tag/v1.0.0").is_err());
        assert!(validate_release_url("https://github.com/attacker/clipper/releases/tag/v1.0.0").is_err());
        assert!(validate_release_url("https://evil.example/github.com/P3nnyS/clipper/releases/tag/v1.0.0").is_err());
        assert!(validate_release_url("https://github.com/P3nnyS/clipper/releases/tag/v1.0.0\r\n").is_err());
        assert!(validate_release_url("https://github.com/P3nnyS/clipper/releases/tag/v1.0.0\nfoo").is_err());
        assert!(validate_release_url("https://github.com/P3nnyS/clipper/releases/tag/v1 0").is_err());
        assert!(validate_release_url("https://github.com/P3nnyS/clipper/releases/tag\\v1.0.0").is_err());
        assert!(validate_release_url("").is_err());
    }

    #[test]
    fn parses_latest_release_json_and_blocks_untrusted_urls() {
        let newer_json = r#"{
            "tag_name": "v1.0.0",
            "name": "Clipper v1.0.0",
            "html_url": "https://github.com/P3nnyS/clipper/releases/tag/v1.0.0",
            "published_at": "2027-01-10T12:00:00Z",
            "draft": false,
            "prerelease": false
        }"#;
        let res = parse_latest_release_json(newer_json, "0.4.0").unwrap();
        assert!(res.update_available);
        assert_eq!(res.current_version, "0.4.0");
        assert_eq!(res.latest_version, "1.0.0");
        assert_eq!(
            res.release_url.as_deref(),
            Some("https://github.com/P3nnyS/clipper/releases/tag/v1.0.0")
        );

        let same_json = r#"{
            "tag_name": "v0.4.0",
            "html_url": "https://github.com/P3nnyS/clipper/releases/tag/v0.4.0",
            "draft": false,
            "prerelease": false
        }"#;
        let res_same = parse_latest_release_json(same_json, "0.4.0").unwrap();
        assert!(!res_same.update_available);
        assert!(res_same.release_url.is_none());

        let pre_json = r#"{
            "tag_name": "v1.0.0-beta.1",
            "html_url": "https://github.com/P3nnyS/clipper/releases/tag/v1.0.0-beta.1",
            "draft": false,
            "prerelease": true
        }"#;
        let res_pre = parse_latest_release_json(pre_json, "0.4.0").unwrap();
        assert!(!res_pre.update_available);
        assert!(res_pre.release_url.is_none());

        let evil_json = r#"{
            "tag_name": "v9.9.9",
            "html_url": "https://evil.example/ClipperSetup.exe",
            "draft": false,
            "prerelease": false
        }"#;
        assert!(parse_latest_release_json(evil_json, "0.4.0").is_err());
    }
}
