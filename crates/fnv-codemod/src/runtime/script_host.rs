use super::{Data, InstanceIdentity};
use crate::modifiers::InstanceGeneration;
use crate::{ApiVersion, Manifest, Package, Runtime};
use anyhow::{ensure, Result};
use fnv_vfs::Vfs;
use std::sync::OnceLock;
use wasmtime::{
    component::{Component, Instance},
    Engine, Store,
};

// Built from guests/codemod-script-host. The bytes never come from a mod package.
const BUNDLED: &[u8] = include_bytes!("../../assets/script_host.wasm");
// Built from crates/fnv-codemod/script-host-v02 for `api = "0.2"` script mods.
const BUNDLED_V02: &[u8] = include_bytes!("../../assets/script_host_v02.wasm");
type ScriptFiles = [(String, Vec<u8>)];

pub(super) struct GuestStart<'a> {
    pub(super) identity: InstanceIdentity,
    pub scripts: Option<&'a ScriptFiles>,
    pub check_only: bool,
    pub generation: InstanceGeneration,
}

pub(super) enum PackageSource {
    Wasm(Vec<u8>),
    ScriptHost(Vec<(String, Vec<u8>)>, ApiVersion),
}

impl PackageSource {
    pub(super) fn read(package: &Package, vfs: Option<&Vfs>) -> Result<Self> {
        match package.manifest.runtime {
            Runtime::Wasm => Ok(Self::Wasm(package.read_bytes(vfs)?)),
            Runtime::ScriptHost => Ok(Self::ScriptHost(
                package.scripts()?,
                package.manifest.api_version()?,
            )),
        }
    }

    pub(super) fn borrow(&self) -> Source<'_> {
        match self {
            Self::Wasm(bytes) => Source::Wasm(bytes),
            Self::ScriptHost(scripts, api) => Source::ScriptHost(scripts, *api),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Source<'a> {
    Wasm(&'a [u8]),
    ScriptHost(&'a ScriptFiles, ApiVersion),
}

impl<'a> Source<'a> {
    pub(super) fn wasm(manifest: &Manifest, bytes: &'a [u8]) -> Result<Self> {
        ensure!(
            manifest.runtime == Runtime::Wasm,
            "load script-host via a package"
        );
        Ok(Self::Wasm(bytes))
    }

    pub(super) fn component(self) -> &'a [u8] {
        match self {
            Self::Wasm(bytes) => bytes,
            Self::ScriptHost(_, api) => bundled(api),
        }
    }

    pub(super) fn scripts(self) -> Option<&'a ScriptFiles> {
        match self {
            Self::Wasm(_) => None,
            Self::ScriptHost(files, _) => Some(files),
        }
    }
}

/// The trusted interpreter bytes for a script-host manifest's API version.
pub(super) fn bundled(api: ApiVersion) -> &'static [u8] {
    match api {
        ApiVersion::V01 => BUNDLED,
        ApiVersion::V02 => BUNDLED_V02,
    }
}

type Cell = OnceLock<Result<Component, wasmtime::Error>>;

pub(super) fn component(engine: &Engine, api: ApiVersion) -> Result<Component> {
    // The untrusted bytes path never uses these cells. All Hosts share one
    // Engine; each bundled API version has its own compiled component.
    static V01: Cell = OnceLock::new();
    static V02: Cell = OnceLock::new();
    let cell = match api {
        ApiVersion::V01 => &V01,
        ApiVersion::V02 => &V02,
    };
    cell.get_or_init(|| Component::new(engine, bundled(api)))
        .as_ref()
        .cloned()
        .map_err(|e| anyhow::anyhow!("compile bundled script host {api}: {e:#}"))
}

pub(super) async fn prepare(
    instance: &Instance,
    store: &mut Store<Data>,
    files: &ScriptFiles,
) -> wasmtime::Result<Result<(), String>> {
    let prepare = instance
        .get_typed_func::<(&ScriptFiles,), (Result<(), String>,)>(&mut *store, "prepare-scripts")?;
    let (result,) = prepare.call_async(store, (files,)).await?;
    Ok(result)
}
