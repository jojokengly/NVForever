/// The backend kind (`--upscaler off|fsr|dlss|sgsr2|bilinear|metalfx`). MetalFX (Apple's `MTLFXTemporalScaler`,
/// `apple/metalfx.rs`) runs on macOS and iPadOS; every platform knows the kind (a Mac's INI loads anywhere) and
/// lists it with the reason it cannot run. It shares FSR's preparation and pass (`fsr.rs`), with
/// Apple's scaler in place of FSR's reconstruction. Bilinear (#2414, `scale.rs`) is no temporal
/// upscaler: the scene drawn smaller and stretched, with no jitter, motion vectors or history,
/// on every GPU.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, clap::ValueEnum)]
pub enum Upscaler {
    #[default]
    Off,
    Fsr,
    Dlss,
    Sgsr2,
    Bilinear,
    #[value(name = "metalfx")]
    MetalFx,
}

impl Upscaler {
    // The tests' list of every kind.
    #[cfg_attr(not(test), allow(dead_code))]
    pub const ALL: [Upscaler; 6] = [Upscaler::Off, Upscaler::Fsr, Upscaler::Dlss, Upscaler::Sgsr2, Upscaler::Bilinear, Upscaler::MetalFx];

    /// The name for log lines (not a settings label: those come from the language files).
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Fsr => "FSR 3.1",
            Self::Dlss => "DLSS",
            Self::Sgsr2 => "SGSR 2",
            Self::Bilinear => "Bilinear",
            Self::MetalFx => "MetalFX",
        }
    }
}

/// The qualities the upscalers offer, in the settings' order. Native AA reconstructs at 1:1
/// (DLSS: DLAA). The `clap` names (`native-aa`, `quality`, `balanced`, `performance`,
/// `ultra-performance`) are the ones `FsrQuality` had.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, clap::ValueEnum)]
pub enum UpscaleQuality {
    NativeAa,
    #[default]
    Quality,
    Balanced,
    Performance,
    UltraPerformance,
}

impl UpscaleQuality {
    // The tests' list of every quality.
    #[cfg_attr(not(test), allow(dead_code))]
    pub const ALL: [UpscaleQuality; 5] =
        [UpscaleQuality::NativeAa, UpscaleQuality::Quality, UpscaleQuality::Balanced, UpscaleQuality::Performance, UpscaleQuality::UltraPerformance];

    /// The name the Upscaling mode row saves, and the older `fsr-upscaling` row saved for FSR at
    /// this quality (`graphics::FSR_CHOICES`).
    pub fn name(self) -> &'static str {
        match self {
            Self::NativeAa => "Native AA",
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
            Self::UltraPerformance => "Ultra Performance",
        }
    }

    pub fn ratio(self) -> f32 {
        match self {
            Self::NativeAa => 1.0,
            Self::Quality => 1.5,
            Self::Balanced => 1.7,
            Self::Performance => 2.0,
            Self::UltraPerformance => 3.0,
        }
    }

    pub fn render_size(self, output: bevy::math::UVec2) -> bevy::math::UVec2 {
        (output.as_vec2() / self.ratio()).as_uvec2().max(bevy::math::UVec2::ONE)
    }
}

/// Which DLSS Super Resolution model DLSS uses (the DLSS model row, `--dlss-model`,
/// `Graphics::dlss_model`): NVIDIA's own pick for each mode, or one of the four presets
/// offered, K, L, M and J, by the letters Streamline's header names them with (`ePresetJ` …)
/// [design: docs/design/dlss-upscaling.md, "The DLSS model"]. The others are left out: A to D
/// are removed, E and F deprecated, G, H, I, N and O "revert to default, not recommended"
/// [documented: Streamline 2.14.16 `include/sl_dlss.h:46-65`]. The number each sends is
/// `dlss::sizing::preset`'s. The `clap` names are `default`, `k`, `l`, `m`, `j`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, clap::ValueEnum)]
pub enum DlssModel {
    #[default]
    Default,
    K,
    L,
    M,
    J,
}

impl DlssModel {
    /// Every model, in the row's order: Default, K, L, M, J [design: the user's order,
    /// 2026-11-12]. K, L and M first as the defaults of the modes [documented: `sl_dlss.h:60-63`].
    pub const ALL: [DlssModel; 5] = [DlssModel::Default, DlssModel::K, DlssModel::L, DlssModel::M, DlssModel::J];

    /// The name the DLSS model row saves, shows and the log says: `Default` or the preset's
    /// letter (the row's label says they are DLSS models, so no "Preset" before it).
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::K => "K",
            Self::L => "L",
            Self::M => "M",
            Self::J => "J",
        }
    }

    /// The model of this name (any case, spaces around it ignored), also by the names the row
    /// saved before (`Preset K` …, kept INIs load); `None`: not one of the five.
    pub fn named(name: &str) -> Option<Self> {
        let name = name.trim();
        let by_name = |n: &str| Self::ALL.into_iter().find(|m| m.name().eq_ignore_ascii_case(n));
        match name.get(..7).filter(|p| p.eq_ignore_ascii_case("preset ")) {
            // `Preset ` and a preset's letter; never `Preset Default`.
            Some(_) => by_name(name[7..].trim()).filter(|m| *m != Self::Default),
            None => by_name(name),
        }
    }
}

/// What the player asks for: the one requested upscaler setting (`Graphics::upscaler`). One
/// value, so FSR and DLSS can never both be asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UpscalerChoice {
    #[default]
    Off,
    Fsr(UpscaleQuality),
    Dlss(UpscaleQuality),
    Sgsr2(UpscaleQuality),
    /// The plain bilinear stretch at a quality (#2414, `scale.rs`): FSR's render sizes, no
    /// jitter, motion vectors or history. Not temporal ([`Self::is_temporal`]).
    Bilinear(UpscaleQuality),
    /// Apple MetalFX Temporal at a quality (macOS): FSR's render sizes and preparation.
    MetalFx(UpscaleQuality),
}

impl UpscalerChoice {
    pub fn new(upscaler: Upscaler, quality: UpscaleQuality) -> Self {
        match upscaler {
            Upscaler::Off => Self::Off,
            Upscaler::Fsr => Self::Fsr(quality),
            Upscaler::Dlss => Self::Dlss(quality),
            Upscaler::Sgsr2 => Self::Sgsr2(quality),
            Upscaler::Bilinear => Self::Bilinear(quality),
            Upscaler::MetalFx => Self::MetalFx(quality),
        }
    }

    /// FSR at `quality`, or off: what the old `Graphics.fsr: Option<FsrQuality>` held.
    pub fn from_fsr(quality: Option<UpscaleQuality>) -> Self {
        quality.map_or(Self::Off, Self::Fsr)
    }

    pub fn upscaler(self) -> Upscaler {
        match self {
            Self::Off => Upscaler::Off,
            Self::Fsr(_) => Upscaler::Fsr,
            Self::Dlss(_) => Upscaler::Dlss,
            Self::Sgsr2(_) => Upscaler::Sgsr2,
            Self::Bilinear(_) => Upscaler::Bilinear,
            Self::MetalFx(_) => Upscaler::MetalFx,
        }
    }

    pub fn quality(self) -> Option<UpscaleQuality> {
        match self {
            Self::Off => None,
            Self::Fsr(q) | Self::Dlss(q) | Self::Sgsr2(q) | Self::Bilinear(q) | Self::MetalFx(q) => Some(q),
        }
    }

    /// The quality when this is FSR; `None` for off and for DLSS.
    pub fn fsr(self) -> Option<UpscaleQuality> {
        match self {
            Self::Fsr(q) => Some(q),
            _ => None,
        }
    }

    /// The quality when this is DLSS.
    pub fn dlss(self) -> Option<UpscaleQuality> {
        match self {
            Self::Dlss(q) => Some(q),
            _ => None,
        }
    }

    pub fn sgsr2(self) -> Option<UpscaleQuality> {
        match self {
            Self::Sgsr2(q) => Some(q),
            _ => None,
        }
    }

    /// The quality when this is the bilinear stretch.
    pub fn bilinear(self) -> Option<UpscaleQuality> {
        match self {
            Self::Bilinear(q) => Some(q),
            _ => None,
        }
    }

    /// A temporal upscaler (FSR, DLSS, SGSR 2, MetalFX): jitter, motion vectors and a history,
    /// the HDR view, the prepasses and the native anti-aliasing replaced. Off and Bilinear are
    /// not: Bilinear only stretches a smaller picture, and the anti-aliasing stays.
    pub fn is_temporal(self) -> bool {
        matches!(self, Self::Fsr(_) | Self::Dlss(_) | Self::Sgsr2(_) | Self::MetalFx(_))
    }

    /// The quality when this is MetalFX.
    pub fn metalfx(self) -> Option<UpscaleQuality> {
        match self {
            Self::MetalFx(q) => Some(q),
            _ => None,
        }
    }

    /// The quality when FSR's preparation and pass draw it: FSR, or MetalFX in FSR's place.
    pub fn fsr_pipeline(self) -> Option<UpscaleQuality> {
        match self {
            Self::Fsr(q) | Self::MetalFx(q) => Some(q),
            _ => None,
        }
    }

    pub fn is_dlss(self) -> bool {
        matches!(self, Self::Dlss(_))
    }

    /// For log lines: `Off`, `FSR 3.1 Quality`, `DLSS Native AA`.
    pub fn describe(self) -> String {
        match self.quality() {
            None => self.upscaler().name().to_string(),
            Some(q) => format!("{} {}", self.upscaler().name(), q.name()),
        }
    }
}

/// Why an upscaler cannot run. The keys are stable (logs, tests, the settings' reasons).
/// Most reasons are made only by the Windows loader (`dlss/win.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Unavailable {
    /// DLSS through Streamline is Windows only.
    NotWindows,
    /// The renderer's backends leave Vulkan out (`WGPU_BACKEND`), or the device is not Vulkan.
    NotVulkan,
    /// The DLSS folder lacks one of its four files (the log names them).
    FilesMissing,
    /// The DLSS folder holds an `nvngx_update.exe`, which Streamline would start unchecked
    /// (docs/spec-notes/streamline.md, "NVIDIA's updater"), or could not be inspected.
    UpdaterInFolder,
    /// The interposer's signature did not verify, or it is not a tested build (its SHA-256,
    /// `nvf-dlss-files` `security.rs` `TESTED_INTERPOSERS`), or a DLL in the folder is not a file of the
    /// tested release with its SHA-256 nor an `nvngx_*.dll` (`dlss/preflight.rs` `RELEASE_DLLS`).
    SignatureRejected,
    /// Streamline would not load or initialise (`LoadLibrary`, exports, `slInit`, the instance).
    StreamlineRefused,
    /// A GPU Bevy might pick lacks what Streamline's device proxy needs, or the pick cannot be
    /// told (the start-up device check).
    DeviceUnsuitable,
    /// DLSS is not supported on this GPU and driver (`slIsFeatureSupported`, no NVIDIA RTX GPU).
    GpuNotSupported,
    /// DLSS stopped producing output in this session (persistent evaluate failure,
    /// `dlss::session_state`).
    EvaluateFailed,
    /// FSR 3.1 cannot run here (not Vulkan, or the GPU lacks its formats and limits).
    FsrUnsupported,
    /// SGSR 2 needs baseline compute and the storage formats used by its WGSL shaders.
    Sgsr2Unsupported,
    /// MetalFX is Apple's: macOS with the Metal renderer only.
    MetalFxUnsupported,
    /// MetalFX's scaler could not be made on this device this session (`fsr::PreparedFsr`);
    /// FSR 3.1 draws in its place where it can.
    MetalFxFailed,
}

/// A signature check's refusal (`nvf-dlss-files` `security`) as the reason DLSS is unavailable.
#[cfg(windows)]
impl From<nvf_dlss_files::security::Reason> for Unavailable {
    fn from(r: nvf_dlss_files::security::Reason) -> Self {
        match r {
            nvf_dlss_files::security::Reason::StreamlineRefused => Unavailable::StreamlineRefused,
            nvf_dlss_files::security::Reason::SignatureRejected => Unavailable::SignatureRejected,
        }
    }
}

impl Unavailable {
    pub fn key(self) -> &'static str {
        match self {
            Self::NotWindows => "not-windows",
            Self::NotVulkan => "not-vulkan",
            Self::FilesMissing => "files-missing",
            Self::UpdaterInFolder => "updater-in-folder",
            Self::SignatureRejected => "signature-rejected",
            Self::StreamlineRefused => "streamline-refused",
            Self::DeviceUnsuitable => "device-unsuitable",
            Self::GpuNotSupported => "gpu-not-supported",
            Self::EvaluateFailed => "evaluate-failed",
            Self::FsrUnsupported => "fsr-unsupported",
            Self::Sgsr2Unsupported => "sgsr2-unsupported",
            Self::MetalFxUnsupported => "metalfx-unsupported",
            Self::MetalFxFailed => "metalfx-failed",
        }
    }

    /// The reason in the settings' words (English; the page translates it as it draws it,
    /// `lang/*.toml`). NVForever's own words [design].
    pub fn words(self) -> &'static str {
        match self {
            Self::NotWindows => "DLSS needs Windows",
            Self::NotVulkan => "DLSS needs the Vulkan renderer",
            Self::FilesMissing => "DLSS files missing: choose Download DLSS… in this list, or put them in the dlss folder beside nvforever.exe, then restart",
            Self::UpdaterInFolder => "The dlss folder holds NVIDIA's updater (nvngx_update.exe): remove it, then restart",
            Self::SignatureRejected => "A file in the dlss folder is not from the tested NVIDIA release (Streamline 2.14.16)",
            Self::StreamlineRefused => "DLSS did not start (the log says why)",
            Self::DeviceUnsuitable => "A graphics card the game may use cannot run DLSS",
            Self::GpuNotSupported => "Not on this GPU or driver (DLSS needs an NVIDIA RTX card)",
            Self::EvaluateFailed => "DLSS stopped working this session; it is tried again at the next start",
            Self::FsrUnsupported => "FSR 3.1 cannot run on this GPU",
            Self::Sgsr2Unsupported => "SGSR 2 cannot run on this GPU",
            Self::MetalFxUnsupported => "MetalFX needs macOS and the Metal renderer",
            Self::MetalFxFailed => "MetalFX could not start on this GPU; FSR 3.1 draws instead",
        }
    }
}
