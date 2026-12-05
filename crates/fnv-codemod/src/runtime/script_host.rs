use super::{Data, InstanceIdentity};
use crate::{Manifest, Package, Runtime};
use anyhow::{ensure, Result};
use fnv_vfs::Vfs;
use std::sync::OnceLock;
use wasmtime::{
    component::{Component, Instance},
    Engine, Store,
};

// Built from guests/codemod-script-host. The bytes never come from a mod package.
const BUNDLED: &[u8] = include_bytes!("../../assets/script_host.wasm");
type ScriptFiles = [(String, Vec<u8>)];

pub(super) struct GuestStart<'a> {
    pub(super) identity: InstanceIdentity,
    pub scripts: Option<&'a ScriptFiles>,
    pub check_only: bool,
}

pub(super) enum PackageSource {
    Wasm(Vec<u8>),
    ScriptHost(Vec<(String, Vec<u8>)>),
}

impl PackageSource {
    pub(super) fn read(package: &Package, vfs: Option<&Vfs>) -> Result<Self> {
        match package.manifest.runtime {
            Runtime::Wasm => Ok(Self::Wasm(package.read_bytes(vfs)?)),
            Runtime::ScriptHost => Ok(Self::ScriptHost(package.scripts()?)),
        }
    }

    pub(super) fn borrow(&self) -> Source<'_> {
        match self {
            Self::Wasm(bytes) => Source::Wasm(bytes),
            Self::ScriptHost(scripts) => Source::ScriptHost(scripts),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Source<'a> {
    Wasm(&'a [u8]),
    ScriptHost(&'a ScriptFiles),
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
            Self::ScriptHost(_) => BUNDLED,
        }
    }

    pub(super) fn scripts(self) -> Option<&'a ScriptFiles> {
        match self {
            Self::Wasm(_) => None,
            Self::ScriptHost(files) => Some(files),
        }
    }
}

pub(super) fn component(engine: &Engine) -> Result<Component> {
    // The untrusted bytes path never uses this cache. All Hosts share one Engine.
    static COMPONENT: OnceLock<Result<Component, wasmtime::Error>> = OnceLock::new();
    COMPONENT
        .get_or_init(|| Component::new(engine, BUNDLED))
        .as_ref()
        .cloned()
        .map_err(|e| anyhow::anyhow!("compile bundled script host: {e:#}"))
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
