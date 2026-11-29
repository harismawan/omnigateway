//! The synthetic device identity kimi ties a session to.
//!
//! Field formats are those Kimi Code CLI 2.8.1 derives from `node:os`
//! (`createKimiDeviceHeaders`, `packages/oauth/src/identity.ts` in the shipped
//! `dist/main.mjs`), confirmed by a local capture on 2026-11-28:
//! `X-Msh-Device-Name` is `os.hostname()`, `X-Msh-Device-Model` is
//! `"macOS <ProductVersion> <arch>"` on Darwin (`"<type> <release> <arch>"`
//! elsewhere), `X-Msh-Os-Version` is `os.release()` — the Darwin kernel
//! release on a Mac, not the marketing version — and `X-Msh-Device-Id` a
//! `randomUUID()` persisted under the CLI home. The values below are made up;
//! only their formats are the client's.
use crate::http::HeaderPair;
use serde_json::{Map, Value, json};

/// The synthetic Mac every new credential claims to be. macOS 15.3.1 runs
/// Darwin 24.3.0; `arm64` is what node reports on Apple silicon.
const DEVICE_NAME: &str = "MacBook-Pro";
const DEVICE_MODEL: &str = "macOS 15.3.1 arm64";
const OS_VERSION: &str = "24.3.0";

/// The pair minted before 2026-11-28 — a hardware identifier and the macOS
/// marketing version, formats the CLI never sent. Read back as the same
/// machine in the client's own format, so an existing credential keeps its
/// device id and name and stops claiming a shape no client produces.
const LEGACY_MODEL: &str = "MacBookPro18,3";
const LEGACY_OS_VERSION: &str = "15.3.1";

/// The client-format pair for a stored one; anything but the exact legacy
/// constants passes through untouched.
fn current<'a>(model: &'a str, os_version: &'a str) -> (&'a str, &'a str) {
    if model == LEGACY_MODEL && os_version == LEGACY_OS_VERSION {
        (DEVICE_MODEL, OS_VERSION)
    } else {
        (model, os_version)
    }
}

/// A synthetic-but-stable device identity.
///
/// Deliberately not read from the host: the operator's hostname is often their
/// name or their employer's asset tag, and it would go upstream on every
/// request. These values are made up once at connect time and then frozen onto
/// the credential — upstream only needs them to be stable, not true.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KimiDevice {
    pub device_id: String,
    pub device_name: String,
    pub device_model: String,
    pub os_version: String,
}

pub fn mint() -> KimiDevice {
    KimiDevice {
        device_id: omni_crypto::codex::uuid_v4_from(&crate::oauth::random_state()),
        device_name: DEVICE_NAME.into(),
        device_model: DEVICE_MODEL.into(),
        os_version: OS_VERSION.into(),
    }
}

/// `deviceFrom`: reads a persisted identity back, minting a fresh one if it is
/// absent. Credentials created before the descriptive fields existed carry
/// only `deviceId`; the missing fields take a fresh mint's values. A stored
/// legacy model/OS pair reads back in the client's format (see `current`).
pub fn from_data(source: Option<&Map<String, Value>>) -> KimiDevice {
    let field = |key: &str| {
        source
            .and_then(|s| s.get(key))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    if let Some(device_id) = field("deviceId") {
        let fresh = mint();
        let (device_model, os_version) = current(
            field("deviceModel").unwrap_or(&fresh.device_model),
            field("osVersion").unwrap_or(&fresh.os_version),
        );
        return KimiDevice {
            device_id: device_id.into(),
            device_name: field("deviceName").unwrap_or(&fresh.device_name).into(),
            device_model: device_model.into(),
            os_version: os_version.into(),
        };
    }
    mint()
}

impl KimiDevice {
    /// The identity as it is frozen onto a credential's `providerData`.
    pub fn map(&self) -> Map<String, Value> {
        let mut out = Map::new();
        omni_ir::deep::insert(&mut out, "deviceId".into(), json!(self.device_id));
        omni_ir::deep::insert(&mut out, "deviceName".into(), json!(self.device_name));
        omni_ir::deep::insert(&mut out, "deviceModel".into(), json!(self.device_model));
        omni_ir::deep::insert(&mut out, "osVersion".into(), json!(self.os_version));
        out
    }

    pub fn headers(&self) -> Vec<HeaderPair> {
        headers(&self.map())
    }
}

/// `kimiDeviceHeaders`: nothing without a non-empty string `deviceId`; the
/// descriptive fields fall back to `"unknown"` (the client's own `asciiHeader`
/// fallback) so a credential minted before they existed keeps claiming the
/// device it always claimed to be. Emitted in the client's captured order:
/// name, model, OS version, then id.
pub fn headers(provider_data: &Map<String, Value>) -> Vec<HeaderPair> {
    let Some(device_id) = provider_data
        .get("deviceId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return Vec::new();
    };
    let str_or_unknown = |key: &str| {
        provider_data
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .to_owned()
    };
    let (model, os_version) = (str_or_unknown("deviceModel"), str_or_unknown("osVersion"));
    let (model, os_version) = current(&model, &os_version);
    vec![
        (
            "X-Msh-Device-Name".into(),
            str_or_unknown("deviceName").into(),
        ),
        ("X-Msh-Device-Model".into(), model.to_owned().into()),
        ("X-Msh-Os-Version".into(), os_version.to_owned().into()),
        ("X-Msh-Device-Id".into(), device_id.to_owned().into()),
    ]
}
