use crate::drivers::ZoneKind;
use crate::engine::{EffectType, RgbEngine, StateFileModel, ZoneInfo, ZoneOverride};
use crate::progress::ProgressCategory;
use crate::system_monitor::IdleTelemetryMode;
use crate::tray_pipe::{
    CliCommand, PipeIpcServer, TRAY_CMD_ALL_OFF, TRAY_CMD_CYBER, TRAY_CMD_EXIT, TRAY_CMD_MUSIC,
    TRAY_CMD_SHOW, TRAY_CMD_SPIDER, TRAY_CMD_STEALTH, TrayIcon, WM_APP_CLI, WM_APP_TRAY,
    decode_png_bgra, is_auto_start_enabled, set_auto_start_enabled,
};
use crate::util::{RgbColor, contains_ci, to_wide_null};
use std::collections::HashMap;
use std::f32::consts::PI;
use std::sync::{Arc, Mutex};
use windows::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED,
    D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_CAP_STYLE_ROUND,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory,
    ID2D1HwndRenderTarget, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, PAINTSTRUCT,
};
use windows::Win32::UI::Controls::Dialogs::{CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE, DEV_BROADCAST_DEVICEINTERFACE_W,
    DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetWindowLongPtrW, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT,
    HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsIconic, IsZoomed, KillTimer, MINMAXINFO,
    NCCALCSIZE_PARAMS, PostQuitMessage, RegisterDeviceNotificationW, RegisterWindowMessageW,
    SW_HIDE, SW_MAXIMIZE,
    SW_MINIMIZE, SW_RESTORE, SW_SHOW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPlacement, ShowWindow, WINDOWPLACEMENT, WM_CHAR, WM_CLOSE, WM_DESTROY,
    WM_DEVICECHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE,
    WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP, WM_SIZE, WM_TIMER,
};
use windows::core::{Interface, PCWSTR};
use windows_numerics::Vector2 as D2D_POINT_2F;

const LOGO_PNG: &[u8] = include_bytes!("../../Assets/SpiderRGB.png");
const TIMER_TICK_ID: usize = 1;
const TIMER_HOTPLUG_ID: usize = 2;
const WM_PRINTCLIENT: u32 = 0x0318;
const TOPBAR_H: f32 = 52.0;

// Sleek obsidian dark-mode palette
const GLASS_CARD: (u8, u8, u8, f32) = (255, 255, 255, 0.042);
const GLASS_CARD_HOV: (u8, u8, u8, f32) = (255, 255, 255, 0.075);
const GLASS_BORDER: (u8, u8, u8, f32) = (255, 255, 255, 0.085);
const GLASS_BORDER_HOV: (u8, u8, u8, f32) = (255, 255, 255, 0.165);
const RECESSED_BG: (u8, u8, u8, f32) = (6, 8, 12, 0.62);
const PANEL_DARK: (u8, u8, u8, f32) = (18, 21, 28, 0.98);
const TEXT_PRIMARY: (u8, u8, u8, f32) = (241, 245, 249, 1.0);
const TEXT_SUB: (u8, u8, u8, f32) = (160, 174, 196, 0.92);
const TEXT_MUTED: (u8, u8, u8, f32) = (114, 128, 150, 0.90);

const QUICK_SWATCHES: [RgbColor; 8] = [
    RgbColor::new(255, 42, 72),
    RgbColor::new(255, 138, 30),
    RgbColor::new(250, 204, 48),
    RgbColor::new(52, 211, 130),
    RgbColor::new(56, 189, 248),
    RgbColor::new(96, 130, 255),
    RgbColor::new(178, 92, 255),
    RgbColor::new(245, 248, 255),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Devices,
    Settings,
    Diagnostics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IconGlyph {
    Strip,
    Ring,
    Spark,
    Music,
    Progress,
    Gauge,
    Focus,
    Usb,
    Gear,
    Palette,
    Power,
    Mouse,
    Keyboard,
    Gpu,
    Board,
    Copy,
    Trash,
    Edit,
    Search,
    Undo,
    Reset,
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ZoneMasterMode {
    Off,
    Solid,
    Custom,
    RainbowWave,
    TwoToneFlow,
    Breathing,
    Comet,
    CyberPulse,
    Fire,
    MusicSpectrum,
    MusicBassPulse,
    MusicMeter,
    ProgressBar,
    TelemetryGauge,
}

impl ZoneMasterMode {
    const ALL: [ZoneMasterMode; 14] = [
        Self::Off,
        Self::Solid,
        Self::Custom,
        Self::RainbowWave,
        Self::TwoToneFlow,
        Self::Breathing,
        Self::Comet,
        Self::CyberPulse,
        Self::Fire,
        Self::MusicSpectrum,
        Self::MusicBassPulse,
        Self::MusicMeter,
        Self::ProgressBar,
        Self::TelemetryGauge,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Solid => "Solid Color",
            Self::Custom => "Custom / Paint",
            Self::RainbowWave => "Rainbow Wave",
            Self::TwoToneFlow => "Two-Tone Flow",
            Self::Breathing => "Breathing",
            Self::Comet => "Comet / Meteor",
            Self::CyberPulse => "Cyber Pulse",
            Self::Fire => "Fire",
            Self::MusicSpectrum => "Music: 15-Band Spectrum",
            Self::MusicBassPulse => "Music: Bass Beat Pulse",
            Self::MusicMeter => "Music: Volume VU Meter",
            Self::ProgressBar => "Progress Bar",
            Self::TelemetryGauge => "Telemetry Gauge",
        }
    }

    fn from_state(st: &StateFileModel, zone_id: &str, cfg_mode: EffectType) -> Self {
        let is_prog = (st.auto_case_progress_overlay && st.progress_zone_id.as_deref() == Some(zone_id))
            || (st.mirror_progress_to_cooler_ring && st.progress_mirror_zone_id.as_deref() == Some(zone_id));
        if is_prog {
            return Self::ProgressBar;
        }
        if st.telemetry_enabled && st.telemetry_zone_id.as_deref() == Some(zone_id) {
            return Self::TelemetryGauge;
        }
        match cfg_mode {
            EffectType::Off => Self::Off,
            EffectType::Solid => Self::Solid,
            EffectType::Custom => Self::Custom,
            EffectType::RainbowWave => Self::RainbowWave,
            EffectType::TwoToneFlow => Self::TwoToneFlow,
            EffectType::Breathing => Self::Breathing,
            EffectType::Comet => Self::Comet,
            EffectType::CyberPulse => Self::CyberPulse,
            EffectType::Fire => Self::Fire,
            EffectType::MusicSpectrum => Self::MusicSpectrum,
            EffectType::MusicBassPulse => Self::MusicBassPulse,
            EffectType::MusicMeter => Self::MusicMeter,
        }
    }

    fn to_effect(self) -> Option<EffectType> {
        match self {
            Self::Off => Some(EffectType::Off),
            Self::Solid => Some(EffectType::Solid),
            Self::Custom => Some(EffectType::Custom),
            Self::RainbowWave => Some(EffectType::RainbowWave),
            Self::TwoToneFlow => Some(EffectType::TwoToneFlow),
            Self::Breathing => Some(EffectType::Breathing),
            Self::Comet => Some(EffectType::Comet),
            Self::CyberPulse => Some(EffectType::CyberPulse),
            Self::Fire => Some(EffectType::Fire),
            Self::MusicSpectrum => Some(EffectType::MusicSpectrum),
            Self::MusicBassPulse => Some(EffectType::MusicBassPulse),
            Self::MusicMeter => Some(EffectType::MusicMeter),
            Self::ProgressBar | Self::TelemetryGauge => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DropdownKind {
    MasterMode,
    EffectMode,
    GlobalEffect,
    PresetList,
    IdleTelemetry,
    MediaFocusPreset,
    GameFocusPreset,
    ProgressZone,
    MirrorZone,
    TelemetryZone,
    AlertZone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SliderKind {
    Brightness,
    Speed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextFieldKind {
    SidebarSearch,
    PresetName,
    NewProfileName,
    WizardName,
    WizardSearch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HitId {
    CapMin,
    CapMax,
    CapClose,
    Nav(Page),
    HeaderRescan,
    HeaderAllOff,
    BackToDevices,
    BackFromSubpage,
    TileWizard,
    // Devices & Zone Inspector
    LightingMasterToggle,
    ZoneCard(usize),
    ZonePowerToggle,
    SetupSelectedZoneBtn,
    ZoneResetBtn,
    UndoBtn,
    CopyToAllBtn,
    MasterModeCombo,
    ModeCombo,
    PrimaryColorBtn,
    SecondaryColorBtn,
    Swatch(usize),
    PaintModeBtn,
    GradientBtn,
    Slider(SliderKind),
    ReverseCheck,
    LedDot(usize),
    // Themes & Music
    PresetCombo,
    LoadPresetBtn,
    GlobalEffectCombo,
    ApplyGlobalEffectBtn,
    PresetNameBox,
    SavePresetBtn,
    DupPresetBtn,
    RenamePresetBtn,
    DeletePresetBtn,
    SaveFlashBtn,
    MusicToggle,
    QuickMusic(usize),
    // Progress
    ProgToggle,
    ProgressZoneCombo,
    MirrorZoneCombo,
    BottomUpCheck,
    ZoneProgPrimaryCheck,
    ZoneProgMirrorCheck,
    ZoneAlertCheck,
    TestDownloadBtn,
    TestCopyBtn,
    TestRenderBtn,
    StopTestBtn,
    // Telemetry
    TelemetryToggle,
    IdleTelemetryCombo,
    TelemetryZoneCombo,
    AlertZoneCombo,
    // Focus
    AutoFocusToggle,
    MediaFocusCombo,
    GameFocusCombo,
    // Controllers & Notices
    ControllerToggle(usize),
    ControllerDetailsBtn(usize),
    NewCtrlEnableBtn(usize),
    NewCtrlKeepOffBtn(usize),
    NoticeDismissBtn,
    RestoreBackupBtn,
    ResetConfigBtn,
    ConfigureHeadersBtn,
    ShowHiddenBtn,
    // Diagnostics
    OpenDiagBtn,
    ExportDiagBtn,
    EnableOpenRgbQuickBtn,
    // Settings
    TrayCloseToggle,
    StartupToggle,
    PipeServerToggle,
    OpenRgbToggle,
    AutoUpdateToggle,
    CheckUpdateBtn,
    ApplyUpdateBtn,
    ShowChangelogBtn,
    ChangelogCloseBtn,
    ChangelogBackdrop,
    // Dropdown
    DropdownItem(usize),
    // Setup Wizard Modal
    WizHeaderTab(usize),
    WizNameBox,
    WizSearchBox,
    WizModelRow(usize),
    WizQtyMinus,
    WizQtyPlus,
    WizChainToggle,
    WizLedMinus,
    WizLedPlus,
    WizIdentifyBtn,
    WizMarkUnusedBtn,
    WizCancelBtn,
    WizSaveBtn,
    WizBackdrop,
    // Discovery Welcome & Popup
    StartDiscoveryBtn,
    DiscRescanBtn,
    DiscCtrlToggle(usize),
    DiscConfigureCtrl(usize),
    DiscProgressCombo,
    DiscCloseBtn,
    DiscDoneBtn,
    DiscBackdrop,
    // Profiles Home & New Profile Modal
    BackToProfiles,
    NewProfileBtn,
    RenameActiveProfileBtn,
    ProfileCard(usize),
    ProfileToggle(usize),
    ProfileDupBtn(usize),
    ProfileDelBtn(usize),
    NewProfNameBox,
    NewProfCreateBtn,
    NewProfCancelBtn,
    NewProfBackdrop,
}

#[derive(Clone, Copy)]
struct RectF {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl RectF {
    const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    fn r(self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
    fn rr(self, radius: f32) -> D2D1_ROUNDED_RECT {
        D2D1_ROUNDED_RECT { rect: self.r(), radiusX: radius, radiusY: radius }
    }
    fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Clone)]
struct HitBox {
    rect: RectF,
    id: HitId,
}

#[derive(Clone)]
struct LedNode {
    zone_id: String,
    led_index: usize,
    tooltip: String,
}

struct OpenDropdown {
    kind: DropdownKind,
    anchor: RectF,
    items: Vec<(String, Option<String>)>,
    selected_idx: usize,
    scroll: usize,
    panel_rect: RectF,
}

struct SetupWizard {
    header_ids: Vec<String>,
    active_header_idx: usize,
    zone_id: String,
    max_leds: usize,
    only_single_led: bool,
    custom_name: String,
    search: String,
    model_id: Option<String>,
    model_label: Option<String>,
    kind: ZoneKind,
    per_unit_leds: usize,
    quantity: usize,
    daisy_chained: bool,
    led_count: usize,
    list_scroll: usize,
    filtered_model_ids: Vec<String>,
}

#[derive(Default)]
struct UpdateUiState {
    checking: bool,
    downloading: bool,
    available: Option<crate::updater::UpdateInfo>,
    status: Option<(String, bool)>,
}

struct DiscoveryModal {
    scroll: usize,
    controller_ids: Vec<String>,
}

struct Fonts {
    brand: IDWriteTextFormat,
    h1: IDWriteTextFormat,
    h2: IDWriteTextFormat,
    card_title: IDWriteTextFormat,
    section: IDWriteTextFormat,
    body: IDWriteTextFormat,
    body_semi: IDWriteTextFormat,
    small: IDWriteTextFormat,
    small_semi: IDWriteTextFormat,
    mono: IDWriteTextFormat,
}

pub struct AppState {
    pub hwnd: HWND,
    pub engine: RgbEngine,
    tray: Option<TrayIcon>,
    pipe: Option<PipeIpcServer>,
    cli_queue: Arc<Mutex<Vec<CliCommand>>>,
    explicit_exit: bool,
    dpi: f32,
    client_w: f32,
    client_h: f32,
    d2d_factory: ID2D1Factory,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    logo_bmp: Option<ID2D1Bitmap>,
    round_stroke: Option<ID2D1StrokeStyle>,
    fonts: Fonts,
    // Navigation & view state
    page: Page,
    in_profile: bool,
    profile_list_names: Vec<String>,
    new_profile_modal: Option<String>,
    renaming_profile: Option<String>,
    selected_zone: Option<String>,
    editing_zone: bool,
    last_active_mode: HashMap<String, EffectType>,
    paint_mode: bool,
    is_dragging_paint: bool,
    dragging_slider: Option<(SliderKind, RectF)>,
    hover_id: Option<HitId>,
    hover_tooltip: Option<(&'static str, RectF)>,
    hover_led: Option<usize>,
    tracking_mouse: bool,
    hit_boxes: Vec<HitBox>,
    led_nodes: Vec<LedNode>,
    zone_list_ids: Vec<String>,
    scroll_y: f32,
    controller_list_ids: Vec<String>,
    // Inputs & overlays
    search_query: String,
    selected_preset: String,
    global_effect: EffectType,
    preset_name_input: String,
    focused_field: Option<TextFieldKind>,
    flash_status: Option<(String, bool)>,
    startup_status: Option<(String, bool)>,
    profile_status: Option<(String, bool)>,
    diag_status: Option<(String, bool)>,
    expanded_controller: Option<String>,
    taskbar_created_msg: u32,
    dropdown: Option<OpenDropdown>,
    wizard: Option<SetupWizard>,
    discovery: Option<DiscoveryModal>,
    custom_colors: [COLORREF; 16],
    timer_interval_ms: u32,
    start_minimized: bool,
    update_state: Arc<Mutex<UpdateUiState>>,
    changelog_modal: Option<(String, String)>,
}

fn c4(t: (u8, u8, u8, f32)) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: t.0 as f32 / 255.0, g: t.1 as f32 / 255.0, b: t.2 as f32 / 255.0, a: t.3 }
}

fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a }
}

fn rgb(c: RgbColor) -> D2D1_COLOR_F {
    rgba(c.r, c.g, c.b, 1.0)
}

fn make_font(
    dw: &IDWriteFactory,
    family: &str,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    wrap: bool,
) -> IDWriteTextFormat {
    let fam_w = to_wide_null(family);
    let loc_w = to_wide_null("en-US");
    let fmt = unsafe {
        dw.CreateTextFormat(
            PCWSTR(fam_w.as_ptr()),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(loc_w.as_ptr()),
        )
        .expect("CreateTextFormat")
    };
    unsafe {
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
        if !wrap {
            let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            let ell = dw.CreateEllipsisTrimmingSign(&fmt).ok();
            let _ = fmt.SetTrimming(&trim, ell.as_ref());
        }
    }
    fmt
}

fn parse_kind(s: &str) -> ZoneKind {
    match s {
        "Ring" => ZoneKind::Ring,
        "Fan" => ZoneKind::Fan,
        "Logo" => ZoneKind::Logo,
        "GpuBar" => ZoneKind::GpuBar,
        "Mouse" => ZoneKind::Mouse,
        "Keyboard" => ZoneKind::Keyboard,
        "Board" => ZoneKind::Board,
        "Accent" => ZoneKind::Accent,
        _ => ZoneKind::Strip,
    }
}

fn zone_glyph(kind: ZoneKind) -> (IconGlyph, RgbColor) {
    match kind {
        ZoneKind::Strip => (IconGlyph::Strip, RgbColor::new(46, 140, 247)),
        ZoneKind::Ring => (IconGlyph::Ring, RgbColor::new(124, 106, 246)),
        ZoneKind::Fan => (IconGlyph::Ring, RgbColor::new(66, 184, 240)),
        ZoneKind::Logo => (IconGlyph::Spark, RgbColor::new(178, 92, 246)),
        ZoneKind::GpuBar => (IconGlyph::Gpu, RgbColor::new(232, 76, 110)),
        ZoneKind::Mouse => (IconGlyph::Mouse, RgbColor::new(62, 200, 140)),
        ZoneKind::Keyboard => (IconGlyph::Keyboard, RgbColor::new(244, 178, 52)),
        ZoneKind::Board => (IconGlyph::Board, RgbColor::new(72, 188, 198)),
        ZoneKind::Accent => (IconGlyph::Power, RgbColor::new(138, 152, 245)),
    }
}

impl AppState {
    pub fn new(hwnd: HWND, start_minimized: bool) -> Box<Self> {
        let d2d_factory: ID2D1Factory = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }.expect("D2D1CreateFactory");
        let dw_factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.expect("DWriteCreateFactory");

        let fonts = Fonts {
            brand: make_font(&dw_factory, "Segoe UI", 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false),
            h1: make_font(&dw_factory, "Segoe UI", 27.0, DWRITE_FONT_WEIGHT_BOLD, false),
            h2: make_font(&dw_factory, "Segoe UI", 16.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false),
            card_title: make_font(&dw_factory, "Segoe UI", 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false),
            section: make_font(&dw_factory, "Segoe UI", 11.2, DWRITE_FONT_WEIGHT_SEMI_BOLD, false),
            body: make_font(&dw_factory, "Segoe UI", 12.8, DWRITE_FONT_WEIGHT_NORMAL, false),
            body_semi: make_font(&dw_factory, "Segoe UI", 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, false),
            small: make_font(&dw_factory, "Segoe UI", 11.3, DWRITE_FONT_WEIGHT_NORMAL, false),
            small_semi: make_font(&dw_factory, "Segoe UI", 11.3, DWRITE_FONT_WEIGHT_SEMI_BOLD, false),
            mono: make_font(&dw_factory, "Consolas", 11.5, DWRITE_FONT_WEIGHT_NORMAL, true),
        };

        let round_stroke = unsafe {
            d2d_factory
                .CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, ..Default::default() },
                    None,
                )
                .ok()
        };

        let mut engine = RgbEngine::new(None);
        engine.start();

        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
        let mut custom_colors = [COLORREF(0x001E1E1E); 16];
        for (i, c) in QUICK_SWATCHES.iter().enumerate() {
            custom_colors[i] = COLORREF(c.to_colorref());
        }

        let cli_queue = Arc::new(Mutex::new(Vec::new()));
        let pipe = if engine.snapshot_state().pipe_server_enabled {
            Some(Self::spawn_pipe_server(hwnd, Arc::clone(&cli_queue)))
        } else {
            None
        };
        let tray = Some(TrayIcon::add(hwnd, LOGO_PNG));
        let first_zone = engine.zones(false).first().map(|z| z.id.clone());

        let mut rc = RECT::default();
        unsafe { let _ = GetClientRect(hwnd, &mut rc); }

        let mut state = Box::new(Self {
            hwnd,
            engine,
            tray,
            pipe,
            cli_queue,
            explicit_exit: false,
            dpi,
            client_w: (rc.right - rc.left) as f32 * 96.0 / dpi,
            client_h: (rc.bottom - rc.top) as f32 * 96.0 / dpi,
            d2d_factory,
            rt: None,
            brush: None,
            logo_bmp: None,
            round_stroke,
            fonts,
            page: Page::Devices,
            in_profile: false,
            profile_list_names: Vec::new(),
            new_profile_modal: None,
            renaming_profile: None,
            selected_zone: first_zone,
            editing_zone: false,
            last_active_mode: HashMap::new(),
            paint_mode: true,
            is_dragging_paint: false,
            dragging_slider: None,
            hover_id: None,
            hover_tooltip: None,
            hover_led: None,
            tracking_mouse: false,
            hit_boxes: Vec::with_capacity(128),
            led_nodes: Vec::with_capacity(128),
            zone_list_ids: Vec::new(),
            scroll_y: 0.0,
            controller_list_ids: Vec::new(),
            search_query: String::new(),
            selected_preset: "Spider Red & Cyan".into(),
            global_effect: EffectType::RainbowWave,
            preset_name_input: String::new(),
            focused_field: None,
            flash_status: None,
            startup_status: None,
            profile_status: None,
            diag_status: None,
            expanded_controller: None,
            taskbar_created_msg: {
                let name = to_wide_null("TaskbarCreated");
                unsafe { RegisterWindowMessageW(PCWSTR(name.as_ptr())) }
            },
            dropdown: None,
            wizard: None,
            discovery: None,
            custom_colors,
            timer_interval_ms: 0,
            start_minimized,
            update_state: Arc::new(Mutex::new(UpdateUiState::default())),
            changelog_modal: None,
        });

        unsafe {
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const i32).cast(), 4);
            let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(), 4);
            let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
                dbcc_size: std::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
                dbcc_devicetype: 5,
                dbcc_reserved: 0,
                dbcc_classguid: HidD_GetHidGuid(),
                dbcc_name: [0],
            };
            let _ = RegisterDeviceNotificationW(hwnd.into(), (&filter as *const DEV_BROADCAST_DEVICEINTERFACE_W).cast(), DEVICE_NOTIFY_WINDOW_HANDLE);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state.as_mut() as *mut AppState as isize);
        }

        if !start_minimized {
            state.set_timer_rate(33);
        }
        #[cfg(not(test))]
        {
            if let Some(txt) = crate::updater::take_pending_changelog() {
                state.changelog_modal = Some((format!("What's new in v{}", env!("CARGO_PKG_VERSION")), txt));
            } else {
                let prev = state.engine.snapshot_state().last_seen_version;
                if let Some(p) = prev.as_deref()
                    && crate::updater::is_newer_version(p, env!("CARGO_PKG_VERSION"))
                {
                    state.changelog_modal = Some((
                        format!("What's new in v{}", env!("CARGO_PKG_VERSION")),
                        crate::updater::CURRENT_VERSION_CHANGELOG.to_string(),
                    ));
                }
            }
            if state.engine.snapshot_state().auto_update_check {
                state.spawn_update_check(true);
            }
        }
        state.update_tray_tooltip();
        state
    }

    fn spawn_pipe_server(hwnd: HWND, queue: Arc<Mutex<Vec<CliCommand>>>) -> PipeIpcServer {
        let hwnd_raw = hwnd.0 as usize;
        PipeIpcServer::start(move |cmd| {
            if let Ok(mut q) = queue.lock() { q.push(cmd); }
            unsafe { let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_APP_CLI, WPARAM(0), LPARAM(0)); }
        })
    }

    fn set_timer_rate(&mut self, ms: u32) {
        if self.timer_interval_ms == ms { return; }
        self.timer_interval_ms = ms;
        unsafe {
            if ms == 0 { let _ = KillTimer(Some(self.hwnd), TIMER_TICK_ID); }
            else { let _ = SetTimer(Some(self.hwnd), TIMER_TICK_ID, ms, None); }
        }
    }

    fn invalidate(&self) {
        unsafe { let _ = InvalidateRect(Some(self.hwnd), None, false); }
    }

    fn update_tray_tooltip(&self) {
        let Some(tray) = self.tray.as_ref() else { return };
        let prog = self.engine.current_progress();
        let st = self.engine.snapshot_state();
        let tip = if prog.is_active && st.auto_case_progress_overlay && st.progress_zone_id.is_some() {
            format!("SpiderRGB - {} ({:.0}%)", prog.category.badge_label(), prog.percent)
        } else if !st.lighting_enabled {
            "SpiderRGB Studio - Off".into()
        } else {
            "SpiderRGB Studio".into()
        };
        tray.update_tooltip(&tip);
    }

    pub fn restore_from_tray(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            if IsIconic(self.hwnd).as_bool() { let _ = ShowWindow(self.hwnd, SW_RESTORE); }
            let _ = SetForegroundWindow(self.hwnd);
        }
        self.set_timer_rate(33);
        self.invalidate();
    }

    pub fn hide_to_tray(&mut self) {
        self.set_timer_rate(0);
        self.rt = None;
        self.brush = None;
        self.logo_bmp = None;
        unsafe { let _ = ShowWindow(self.hwnd, SW_HIDE); }
    }

    pub fn handle_cli(&mut self, cmd: CliCommand) {
        match cmd.action.as_str() {
            "progress" | "progress-done" => {
                let cat = cmd.category.as_deref().map(ProgressCategory::from_str_ci).unwrap_or(ProgressCategory::General);
                self.engine.set_external_progress(cmd.percent, cmd.label.as_deref(), cat, cmd.action == "progress-done");
            }
            "progress-off" => self.engine.clear_external_progress(),
            "preset" => {
                if let Some(p) = cmd.preset.as_deref() && self.engine.apply_preset(p) {
                    self.selected_preset = p.to_string();
                }
            }
            _ => self.restore_from_tray(),
        }
        self.engine.refresh_frames_now();
        self.update_tray_tooltip();
        if !self.start_minimized || unsafe { !IsIconic(self.hwnd).as_bool() } {
            self.invalidate();
        }
    }

    pub fn exit_cleanly(&mut self) {
        self.explicit_exit = true;
        self.engine.set_calibration(None);
        self.set_timer_rate(0);
        self.pipe.take();
        self.tray.take();
        self.engine.flush_pending_save();
        unsafe { let _ = DestroyWindow(self.hwnd); }
    }

    fn create_logo_bitmap(rt: &ID2D1RenderTarget) -> Option<ID2D1Bitmap> {
        let mut pixels = decode_png_bgra(LOGO_PNG, 48)?;
        for px in pixels.chunks_exact_mut(4) {
            let a = px[3] as u32;
            px[0] = ((px[0] as u32 * a) / 255) as u8;
            px[1] = ((px[1] as u32 * a) / 255) as u8;
            px[2] = ((px[2] as u32 * a) / 255) as u8;
        }
        let bprops = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe { rt.CreateBitmap(D2D_SIZE_U { width: 48, height: 48 }, Some(pixels.as_ptr().cast()), 48 * 4, &bprops).ok() }
    }

    fn ensure_resources(&mut self) -> Option<ID2D1HwndRenderTarget> {
        if let Some(rt) = &self.rt { return Some(rt.clone()); }
        let mut rc = RECT::default();
        unsafe { let _ = GetClientRect(self.hwnd, &mut rc); }
        let pw = (rc.right - rc.left).max(1) as u32;
        let ph = (rc.bottom - rc.top).max(1) as u32;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: self.dpi,
            dpiY: self.dpi,
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.hwnd,
            pixelSize: D2D_SIZE_U { width: pw, height: ph },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let rt = unsafe { self.d2d_factory.CreateHwndRenderTarget(&props, &hwnd_props).ok()? };
        let br = unsafe { rt.CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None).ok()? };
        let base: ID2D1RenderTarget = rt.cast().ok()?;
        self.logo_bmp = Self::create_logo_bitmap(&base);
        self.client_w = pw as f32 * 96.0 / self.dpi;
        self.client_h = ph as f32 * 96.0 / self.dpi;
        self.brush = Some(br);
        self.rt = Some(rt.clone());
        Some(rt)
    }

    pub fn render_to_dc(&mut self, hdc: windows::Win32::Graphics::Gdi::HDC) {
        let mut rc = RECT::default();
        unsafe { let _ = GetClientRect(self.hwnd, &mut rc); }
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: self.dpi,
            dpiY: self.dpi,
            ..Default::default()
        };
        let Ok(dc_rt) = (unsafe { self.d2d_factory.CreateDCRenderTarget(&props) }) else { return };
        if unsafe { dc_rt.BindDC(hdc, &rc) }.is_err() { return }
        let Ok(br) = (unsafe { dc_rt.CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None) }) else { return };
        let rt: ID2D1RenderTarget = dc_rt.cast().unwrap();
        let prev = self.logo_bmp.take();
        self.logo_bmp = Self::create_logo_bitmap(&rt);
        self.client_w = (rc.right - rc.left).max(1) as f32 * 96.0 / self.dpi;
        self.client_h = (rc.bottom - rc.top).max(1) as f32 * 96.0 / self.dpi;
        let _ = self.render_with_rt(&rt, &br);
        self.logo_bmp = prev;
    }

    pub fn render(&mut self) {
        let Some(rt_h) = self.ensure_resources() else { return };
        let Some(br) = self.brush.clone() else { return };
        let rt: ID2D1RenderTarget = rt_h.cast().unwrap();
        if !self.render_with_rt(&rt, &br) {
            self.rt = None;
            self.brush = None;
            self.logo_bmp = None;
        }
    }

    fn on_resize(&mut self, pw: u32, ph: u32) {
        if pw == 0 || ph == 0 { return; }
        self.dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32;
        self.client_w = pw as f32 * 96.0 / self.dpi;
        self.client_h = ph as f32 * 96.0 / self.dpi;
        if let Some(rt) = &self.rt {
            unsafe {
                rt.SetDpi(self.dpi, self.dpi);
                let _ = rt.Resize(&D2D_SIZE_U { width: pw, height: ph });
            }
        }
        self.invalidate();
    }

    // --- Clean Direct2D primitives ---
    fn draw_text(
        &self,
        rt: &ID2D1RenderTarget,
        br: &ID2D1SolidColorBrush,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: RectF,
        color: D2D1_COLOR_F,
        align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    ) {
        let w: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let _ = fmt.SetTextAlignment(align);
            br.SetColor(&color);
            rt.DrawText(&w, fmt, &rect.r(), br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    fn fill_rr(&self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, rect: RectF, r: f32, c: D2D1_COLOR_F) {
        unsafe { br.SetColor(&c); rt.FillRoundedRectangle(&rect.rr(r), br); }
    }

    fn stroke_rr(&self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, rect: RectF, r: f32, c: D2D1_COLOR_F, w: f32) {
        unsafe { br.SetColor(&c); rt.DrawRoundedRectangle(&rect.rr(r), br, w, None); }
    }

    fn fill_card(&self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, rect: RectF, r: f32, bg: D2D1_COLOR_F, bd: D2D1_COLOR_F) {
        self.fill_rr(rt, br, rect, r, bg);
        self.stroke_rr(rt, br, rect, r, bd, 1.0);
    }

    fn draw_atmospheric_bg(&self, rt: &ID2D1RenderTarget, w: f32, h: f32) {
        // Deep obsidian dark-mode canvas with subtle ambient depth
        let stops = [
            D2D1_GRADIENT_STOP { position: 0.0, color: rgba(14, 17, 23, 1.0) },
            D2D1_GRADIENT_STOP { position: 0.55, color: rgba(11, 14, 19, 1.0) },
            D2D1_GRADIENT_STOP { position: 1.0, color: rgba(9, 11, 16, 1.0) },
        ];
        unsafe {
            if let Ok(sc) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: D2D_POINT_2F { X: 0.0, Y: 0.0 },
                    endPoint: D2D_POINT_2F { X: w, Y: h },
                };
                if let Ok(lbr) = rt.CreateLinearGradientBrush(&props, None, &sc) {
                    rt.FillRectangle(&RectF::new(0.0, 0.0, w, h).r(), &lbr);
                }
            }
        }
        // Subtle cool-toned depth glows (kept dark so the UI stays crisp dark mode)
        self.draw_radial_glow(rt, w * 0.88, h * 0.12, w * 0.48, h * 0.52, RgbColor::new(24, 96, 112), 0.16);
        self.draw_radial_glow(rt, w * 0.12, h * 0.18, w * 0.36, h * 0.44, RgbColor::new(52, 62, 118), 0.11);
        self.draw_radial_glow(rt, w * 0.72, h * 0.96, w * 0.42, h * 0.42, RgbColor::new(20, 58, 86), 0.12);
    }

    fn draw_radial_glow(&self, rt: &ID2D1RenderTarget, cx: f32, cy: f32, rx: f32, ry: f32, col: RgbColor, alpha: f32) {
        let stops = [
            D2D1_GRADIENT_STOP { position: 0.0, color: rgba(col.r, col.g, col.b, alpha) },
            D2D1_GRADIENT_STOP { position: 1.0, color: rgba(col.r, col.g, col.b, 0.0) },
        ];
        unsafe {
            if let Ok(sc) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                    center: D2D_POINT_2F { X: cx, Y: cy },
                    gradientOriginOffset: D2D_POINT_2F::default(),
                    radiusX: rx,
                    radiusY: ry,
                };
                if let Ok(rbr) = rt.CreateRadialGradientBrush(&props, None, &sc) {
                    rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy }, radiusX: rx, radiusY: ry }, &rbr);
                }
            }
        }
    }

    fn draw_glyph(&self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, g: IconGlyph, cx: f32, cy: f32, sz: f32, col: D2D1_COLOR_F) {
        let r = sz * 0.5;
        unsafe {
            br.SetColor(&col);
            let s = self.round_stroke.as_ref();
            match g {
                IconGlyph::Strip => {
                    rt.DrawRoundedRectangle(&RectF::new(cx - r * 0.9, cy - r * 0.5, r * 1.8, r).rr(2.5), br, 1.6, None);
                    for k in -1..=1 {
                        rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx + k as f32 * r * 0.48, Y: cy }, radiusX: r * 0.16, radiusY: r * 0.16 }, br);
                    }
                }
                IconGlyph::Ring => {
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy }, radiusX: r * 0.82, radiusY: r * 0.82 }, br, 1.9, None);
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy }, radiusX: r * 0.34, radiusY: r * 0.34 }, br, 1.5, None);
                }
                IconGlyph::Spark | IconGlyph::Palette => {
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy }, radiusX: r * 0.82, radiusY: r * 0.82 }, br, 1.6, None);
                    for (dx, dy) in [(-0.32, -0.25), (0.30, -0.28), (-0.18, 0.32)] {
                        rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx + dx * r, Y: cy + dy * r }, radiusX: r * 0.16, radiusY: r * 0.16 }, br);
                    }
                }
                IconGlyph::Music => {
                    rt.DrawLine(D2D_POINT_2F { X: cx - r * 0.35, Y: cy + r * 0.5 }, D2D_POINT_2F { X: cx - r * 0.35, Y: cy - r * 0.65 }, br, 1.6, s);
                    rt.DrawLine(D2D_POINT_2F { X: cx + r * 0.55, Y: cy + r * 0.3 }, D2D_POINT_2F { X: cx + r * 0.55, Y: cy - r * 0.82 }, br, 1.6, s);
                    rt.DrawLine(D2D_POINT_2F { X: cx - r * 0.35, Y: cy - r * 0.65 }, D2D_POINT_2F { X: cx + r * 0.55, Y: cy - r * 0.82 }, br, 1.8, s);
                    rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx - r * 0.52, Y: cy + r * 0.55 }, radiusX: r * 0.25, radiusY: r * 0.2 }, br);
                    rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx + r * 0.38, Y: cy + r * 0.36 }, radiusX: r * 0.25, radiusY: r * 0.2 }, br);
                }
                IconGlyph::Progress => {
                    rt.DrawRoundedRectangle(&RectF::new(cx - r * 0.9, cy - r * 0.42, r * 1.8, r * 0.84).rr(3.5), br, 1.6, None);
                    rt.FillRoundedRectangle(&RectF::new(cx - r * 0.7, cy - r * 0.2, r * 0.95, r * 0.4).rr(2.0), br);
                }
                IconGlyph::Gauge => {
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy + r * 0.06 }, radiusX: r * 0.82, radiusY: r * 0.82 }, br, 1.6, None);
                    rt.DrawLine(D2D_POINT_2F { X: cx, Y: cy + r * 0.14 }, D2D_POINT_2F { X: cx + r * 0.45, Y: cy - r * 0.35 }, br, 1.7, s);
                    rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy + r * 0.14 }, radiusX: r * 0.18, radiusY: r * 0.18 }, br);
                }
                IconGlyph::Focus => {
                    rt.DrawRoundedRectangle(&RectF::new(cx - r * 0.85, cy - r * 0.65, r * 1.7, r * 1.15).rr(2.0), br, 1.6, None);
                    rt.DrawLine(D2D_POINT_2F { X: cx - r * 0.35, Y: cy + r * 0.78 }, D2D_POINT_2F { X: cx + r * 0.35, Y: cy + r * 0.78 }, br, 1.6, s);
                }
                IconGlyph::Usb => {
                    rt.DrawLine(D2D_POINT_2F { X: cx, Y: cy + r * 0.78 }, D2D_POINT_2F { X: cx, Y: cy - r * 0.65 }, br, 1.6, s);
                    rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy + r * 0.72 }, radiusX: r * 0.2, radiusY: r * 0.2 }, br);
                    rt.DrawLine(D2D_POINT_2F { X: cx, Y: cy + r * 0.2 }, D2D_POINT_2F { X: cx - r * 0.48, Y: cy - r * 0.18 }, br, 1.5, s);
                    rt.DrawLine(D2D_POINT_2F { X: cx, Y: cy + r * 0.05 }, D2D_POINT_2F { X: cx + r * 0.48, Y: cy - r * 0.32 }, br, 1.5, s);
                    rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy - r * 0.72 }, radiusX: r * 0.16, radiusY: r * 0.16 }, br);
                }
                IconGlyph::Gear => {
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy }, radiusX: r * 0.56, radiusY: r * 0.56 }, br, 1.8, None);
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy }, radiusX: r * 0.22, radiusY: r * 0.22 }, br, 1.4, None);
                    for k in 0..8 {
                        let a = k as f32 * PI / 4.0;
                        rt.DrawLine(D2D_POINT_2F { X: cx + a.cos() * r * 0.64, Y: cy + a.sin() * r * 0.64 }, D2D_POINT_2F { X: cx + a.cos() * r * 0.9, Y: cy + a.sin() * r * 0.9 }, br, 1.7, s);
                    }
                }
                IconGlyph::Power => {
                    rt.DrawLine(D2D_POINT_2F { X: cx, Y: cy - r * 0.78 }, D2D_POINT_2F { X: cx, Y: cy }, br, 1.8, s);
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy + r * 0.08 }, radiusX: r * 0.7, radiusY: r * 0.7 }, br, 1.6, None);
                }
                IconGlyph::Mouse => {
                    rt.DrawRoundedRectangle(&RectF::new(cx - r * 0.56, cy - r * 0.85, r * 1.12, r * 1.7).rr(r * 0.54), br, 1.6, None);
                    rt.DrawLine(D2D_POINT_2F { X: cx, Y: cy - r * 0.45 }, D2D_POINT_2F { X: cx, Y: cy - r * 0.08 }, br, 1.6, s);
                }
                IconGlyph::Keyboard => {
                    rt.DrawRoundedRectangle(&RectF::new(cx - r * 0.92, cy - r * 0.56, r * 1.84, r * 1.12).rr(2.5), br, 1.6, None);
                    rt.DrawLine(D2D_POINT_2F { X: cx - r * 0.55, Y: cy + r * 0.25 }, D2D_POINT_2F { X: cx + r * 0.55, Y: cy + r * 0.25 }, br, 1.5, s);
                }
                IconGlyph::Gpu => {
                    rt.DrawRoundedRectangle(&RectF::new(cx - r * 0.92, cy - r * 0.48, r * 1.84, r * 0.96).rr(2.5), br, 1.6, None);
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx - r * 0.34, Y: cy }, radiusX: r * 0.24, radiusY: r * 0.24 }, br, 1.4, None);
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx + r * 0.34, Y: cy }, radiusX: r * 0.24, radiusY: r * 0.24 }, br, 1.4, None);
                }
                IconGlyph::Board => {
                    rt.DrawRoundedRectangle(&RectF::new(cx - r * 0.72, cy - r * 0.85, r * 1.44, r * 1.7).rr(2.0), br, 1.6, None);
                    rt.DrawRoundedRectangle(&RectF::new(cx - r * 0.35, cy - r * 0.4, r * 0.7, r * 0.7).rr(1.0), br, 1.4, None);
                }
                IconGlyph::Copy => {
                    rt.DrawRoundedRectangle(&RectF::new(cx - r * 0.25, cy - r * 0.65, r * 0.92, r * 1.05).rr(1.6), br, 1.4, None);
                    rt.DrawRoundedRectangle(&RectF::new(cx - r * 0.68, cy - r * 0.28, r * 0.92, r * 1.05).rr(1.6), br, 1.4, None);
                }
                IconGlyph::Trash => {
                    rt.DrawLine(D2D_POINT_2F { X: cx - r * 0.72, Y: cy - r * 0.45 }, D2D_POINT_2F { X: cx + r * 0.72, Y: cy - r * 0.45 }, br, 1.5, self.round_stroke.as_ref());
                    rt.DrawLine(D2D_POINT_2F { X: cx - r * 0.28, Y: cy - r * 0.72 }, D2D_POINT_2F { X: cx + r * 0.28, Y: cy - r * 0.72 }, br, 1.5, self.round_stroke.as_ref());
                    rt.DrawRoundedRectangle(&RectF::new(cx - r * 0.54, cy - r * 0.38, r * 1.08, r * 1.15).rr(1.8), br, 1.4, None);
                }
                IconGlyph::Edit => {
                    rt.DrawLine(D2D_POINT_2F { X: cx - r * 0.6, Y: cy + r * 0.62 }, D2D_POINT_2F { X: cx + r * 0.45, Y: cy - r * 0.43 }, br, 2.0, self.round_stroke.as_ref());
                    rt.DrawLine(D2D_POINT_2F { X: cx + r * 0.25, Y: cy - r * 0.65 }, D2D_POINT_2F { X: cx + r * 0.68, Y: cy - r * 0.22 }, br, 1.6, self.round_stroke.as_ref());
                    rt.DrawLine(D2D_POINT_2F { X: cx - r * 0.72, Y: cy + r * 0.72 }, D2D_POINT_2F { X: cx - r * 0.38, Y: cy + r * 0.62 }, br, 1.4, self.round_stroke.as_ref());
                }
                IconGlyph::Search => {
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx - r * 0.14, Y: cy - r * 0.14 }, radiusX: r * 0.52, radiusY: r * 0.52 }, br, 1.6, None);
                    rt.DrawLine(D2D_POINT_2F { X: cx + r * 0.26, Y: cy + r * 0.26 }, D2D_POINT_2F { X: cx + r * 0.72, Y: cy + r * 0.72 }, br, 1.7, self.round_stroke.as_ref());
                }
                IconGlyph::Undo => {
                    rt.DrawLine(D2D_POINT_2F { X: cx - r * 0.62, Y: cy - r * 0.15 }, D2D_POINT_2F { X: cx + r * 0.45, Y: cy - r * 0.15 }, br, 1.6, self.round_stroke.as_ref());
                    rt.DrawLine(D2D_POINT_2F { X: cx + r * 0.45, Y: cy - r * 0.15 }, D2D_POINT_2F { X: cx + r * 0.45, Y: cy + r * 0.45 }, br, 1.6, self.round_stroke.as_ref());
                    rt.DrawLine(D2D_POINT_2F { X: cx - r * 0.62, Y: cy - r * 0.15 }, D2D_POINT_2F { X: cx - r * 0.24, Y: cy - r * 0.52 }, br, 1.6, self.round_stroke.as_ref());
                    rt.DrawLine(D2D_POINT_2F { X: cx - r * 0.62, Y: cy - r * 0.15 }, D2D_POINT_2F { X: cx - r * 0.24, Y: cy + r * 0.22 }, br, 1.6, self.round_stroke.as_ref());
                }
                IconGlyph::Reset => {
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy }, radiusX: r * 0.58, radiusY: r * 0.58 }, br, 1.5, None);
                    rt.DrawLine(D2D_POINT_2F { X: cx + r * 0.22, Y: cy - r * 0.76 }, D2D_POINT_2F { X: cx + r * 0.58, Y: cy - r * 0.46 }, br, 1.6, self.round_stroke.as_ref());
                    rt.DrawLine(D2D_POINT_2F { X: cx + r * 0.22, Y: cy - r * 0.30 }, D2D_POINT_2F { X: cx + r * 0.58, Y: cy - r * 0.46 }, br, 1.6, self.round_stroke.as_ref());
                }
                IconGlyph::Info => {
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy }, radiusX: r * 0.68, radiusY: r * 0.68 }, br, 1.5, None);
                    rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy - r * 0.28 }, radiusX: 1.2, radiusY: 1.2 }, br);
                    rt.DrawLine(D2D_POINT_2F { X: cx, Y: cy - r * 0.02 }, D2D_POINT_2F { X: cx, Y: cy + r * 0.36 }, br, 1.6, self.round_stroke.as_ref());
                }
            }
        }
    }

    fn draw_icon_badge(&self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, x: f32, y: f32, sz: f32, color: RgbColor, glyph: IconGlyph) {
        self.fill_rr(rt, br, RectF::new(x, y, sz, sz), sz * 0.27, rgba(color.r, color.g, color.b, 0.92));
        self.draw_glyph(rt, br, glyph, x + sz * 0.5, y + sz * 0.5, sz * 0.52, rgba(255, 255, 255, 0.96));
    }

    fn draw_toggle(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, x: f32, y: f32, on: bool, id: HitId) {
        let rect = RectF::new(x, y, 42.0, 22.0);
        let hov = self.hover_id == Some(id);
        let (bg, bd, thumb, tx) = if on {
            (rgba(56, 160, 240, 0.88), rgba(145, 210, 255, 0.9), rgba(255, 255, 255, 1.0), x + 31.0)
        } else {
            (rgba(255, 255, 255, 0.12), rgba(255, 255, 255, if hov { 0.34 } else { 0.22 }), rgba(226, 232, 240, 0.9), x + 11.0)
        };
        self.fill_card(rt, br, rect, 11.0, bg, bd);
        unsafe {
            br.SetColor(&thumb);
            rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: tx, Y: y + 11.0 }, radiusX: 7.5, radiusY: 7.5 }, br);
        }
        self.hit_boxes.push(HitBox { rect, id });
    }

    fn draw_glass_button(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, rect: RectF, label: &str, style: u8, id: HitId) {
        let hov = self.hover_id == Some(id);
        let (bg, bd, fg) = match style {
            1 => (if hov { rgba(96, 158, 252, 0.42) } else { rgba(86, 142, 240, 0.30) }, rgba(164, 204, 255, 0.55), c4(TEXT_PRIMARY)),
            2 => (if hov { rgba(225, 65, 92, 0.40) } else { rgba(225, 65, 92, 0.22) }, rgba(255, 140, 160, 0.42), rgba(255, 232, 236, 1.0)),
            _ => (if hov { rgba(255, 255, 255, 0.14) } else { rgba(255, 255, 255, 0.08) }, rgba(255, 255, 255, if hov { 0.26 } else { 0.16 }), c4(TEXT_PRIMARY)),
        };
        self.fill_card(rt, br, rect, 8.0, bg, bd);
        self.draw_text(rt, br, label, &self.fonts.body_semi, rect, fg, DWRITE_TEXT_ALIGNMENT_CENTER);
        self.hit_boxes.push(HitBox { rect, id });
    }

    fn draw_icon_button(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, rect: RectF, glyph: IconGlyph, style: u8, id: HitId, tooltip: &'static str) {
        let hov = self.hover_id == Some(id);
        let (bg, bd, fg) = match style {
            1 => (if hov { rgba(96, 158, 252, 0.40) } else { rgba(86, 142, 240, 0.24) }, rgba(164, 204, 255, 0.50), rgba(224, 240, 255, 1.0)),
            2 => (if hov { rgba(225, 65, 92, 0.38) } else { rgba(225, 65, 92, 0.18) }, rgba(255, 140, 160, 0.40), rgba(255, 210, 218, 1.0)),
            _ => (if hov { rgba(255, 255, 255, 0.14) } else { rgba(255, 255, 255, 0.06) }, rgba(255, 255, 255, if hov { 0.24 } else { 0.12 }), rgba(226, 232, 240, 0.94)),
        };
        self.fill_card(rt, br, rect, 8.0, bg, bd);
        let sz = (rect.w.min(rect.h) * 0.52).clamp(11.0, 16.0);
        self.draw_glyph(rt, br, glyph, rect.x + rect.w * 0.5, rect.y + rect.h * 0.5, sz, fg);
        if hov && !tooltip.is_empty() {
            self.hover_tooltip = Some((tooltip, rect));
        }
        self.hit_boxes.push(HitBox { rect, id });
    }

    fn draw_combo(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, rect: RectF, label: &str, id: HitId) {
        let hov = self.hover_id == Some(id);
        self.fill_card(rt, br, rect, 8.0, c4(RECESSED_BG), rgba(255, 255, 255, if hov { 0.22 } else { 0.11 }));
        self.draw_text(rt, br, label, &self.fonts.body, RectF::new(rect.x + 12.0, rect.y, rect.w - 32.0, rect.h), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        let cx = rect.x + rect.w - 16.0;
        let cy = rect.y + rect.h * 0.5;
        unsafe {
            br.SetColor(&rgba(226, 232, 240, 0.75));
            rt.DrawLine(D2D_POINT_2F { X: cx - 4.0, Y: cy - 2.0 }, D2D_POINT_2F { X: cx, Y: cy + 2.5 }, br, 1.5, self.round_stroke.as_ref());
            rt.DrawLine(D2D_POINT_2F { X: cx, Y: cy + 2.5 }, D2D_POINT_2F { X: cx + 4.0, Y: cy - 2.0 }, br, 1.5, self.round_stroke.as_ref());
        }
        self.hit_boxes.push(HitBox { rect, id });
    }

    fn draw_checkbox(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, x: f32, y: f32, w: f32, label: &str, checked: bool, id: HitId) {
        let box_r = RectF::new(x, y + 3.0, 17.0, 17.0);
        let hov = self.hover_id == Some(id);
        let (bg, bd) = if checked {
            (rgba(56, 160, 240, 0.88), rgba(145, 210, 255, 0.9))
        } else {
            (rgba(255, 255, 255, 0.08), rgba(255, 255, 255, if hov { 0.36 } else { 0.24 }))
        };
        self.fill_card(rt, br, box_r, 5.0, bg, bd);
        if checked {
            unsafe {
                br.SetColor(&rgba(255, 255, 255, 1.0));
                rt.DrawLine(D2D_POINT_2F { X: x + 4.0, Y: y + 11.5 }, D2D_POINT_2F { X: x + 7.2, Y: y + 14.8 }, br, 1.9, self.round_stroke.as_ref());
                rt.DrawLine(D2D_POINT_2F { X: x + 7.2, Y: y + 14.8 }, D2D_POINT_2F { X: x + 13.0, Y: y + 7.8 }, br, 1.9, self.round_stroke.as_ref());
            }
        }
        self.draw_text(rt, br, label, &self.fonts.body, RectF::new(x + 26.0, y, w - 26.0, 23.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.hit_boxes.push(HitBox { rect: RectF::new(x, y, w, 23.0), id });
    }

    fn draw_slider(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, rect: RectF, val: i32, min_v: i32, max_v: i32, kind: SliderKind) {
        let t = ((val - min_v) as f32 / (max_v - min_v).max(1) as f32).clamp(0.0, 1.0);
        let cy = rect.y + rect.h * 0.5;
        self.fill_rr(rt, br, RectF::new(rect.x, cy - 2.5, rect.w, 5.0), 2.5, rgba(255, 255, 255, 0.16));
        if rect.w * t > 1.0 {
            self.fill_rr(rt, br, RectF::new(rect.x, cy - 2.5, rect.w * t, 5.0), 2.5, rgba(96, 188, 255, 0.95));
        }
        let tx = rect.x + rect.w * t;
        unsafe {
            br.SetColor(&rgba(255, 255, 255, 1.0));
            rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: tx, Y: cy }, radiusX: 7.5, radiusY: 7.5 }, br);
            br.SetColor(&rgba(56, 160, 240, 0.95));
            rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { X: tx, Y: cy }, radiusX: 7.5, radiusY: 7.5 }, br, 2.0, None);
        }
        self.hit_boxes.push(HitBox { rect, id: HitId::Slider(kind) });
    }

    fn draw_setting_row_card(
        &mut self,
        rt: &ID2D1RenderTarget,
        br: &ID2D1SolidColorBrush,
        rect: RectF,
        badge_color: RgbColor,
        glyph: IconGlyph,
        title: &str,
        desc: &str,
        on: bool,
        id: HitId,
    ) {
        self.fill_card(rt, br, rect, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
        self.draw_icon_badge(rt, br, rect.x + 18.0, rect.y + (rect.h - 38.0) * 0.5, 38.0, badge_color, glyph);
        self.draw_text(rt, br, title, &self.fonts.card_title, RectF::new(rect.x + 70.0, rect.y + 13.0, rect.w - 146.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, desc, &self.fonts.small, RectF::new(rect.x + 70.0, rect.y + 34.0, rect.w - 146.0, 20.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_toggle(rt, br, rect.x + rect.w - 60.0, rect.y + (rect.h - 22.0) * 0.5, on, id);
    }

    // --- Main Frame ---
    fn render_with_rt(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush) -> bool {
        let rt = rt.clone();
        let br = br.clone();
        self.hit_boxes.clear();
        self.led_nodes.clear();
        self.hover_tooltip = None;

        let w = self.client_w;
        let h = self.client_h;
        let st = self.engine.snapshot_state();
        let ctrls = self.engine.controllers();
        let zones = self.engine.zones(false);
        let uncfg = self.engine.unconfigured_passive_headers();
        let prog = self.engine.current_progress();
        let tel = self.engine.current_telemetry();
        let frames = self.engine.copy_latest_frames();

        if let Some(sel) = &self.selected_zone {
            if !zones.iter().any(|z| &z.id == sel) {
                self.selected_zone = zones.first().map(|z| z.id.clone());
                self.editing_zone = false;
            }
        } else {
            self.selected_zone = zones.first().map(|z| z.id.clone());
        }
        self.zone_list_ids = zones.iter().map(|z| z.id.clone()).collect();
        self.controller_list_ids = ctrls.iter().map(|c| c.id.clone()).collect();

        unsafe { rt.BeginDraw(); }
        self.draw_atmospheric_bg(&rt, w, h);

        // Minimalist slim top bar (no heavy sidebar or center tabs!)
        self.fill_rr(&rt, &br, RectF::new(0.0, 0.0, w, TOPBAR_H), 0.0, rgba(7, 9, 13, 0.68));
        unsafe {
            br.SetColor(&rgba(255, 255, 255, 0.065));
            rt.DrawLine(D2D_POINT_2F { X: 0.0, Y: TOPBAR_H }, D2D_POINT_2F { X: w, Y: TOPBAR_H }, &br, 1.0, None);
        }

        // Top-left brand mark
        let brand_r = RectF::new(18.0, 10.0, 146.0, 32.0);
        if let Some(bmp) = &self.logo_bmp {
            unsafe { rt.DrawBitmap(bmp, Some(&RectF::new(20.0, 12.0, 28.0, 28.0).r()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None); }
        }
        self.draw_text(&rt, &br, "SpiderRGB", &self.fonts.brand, RectF::new(56.0, 10.0, 108.0, 32.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.hit_boxes.push(HitBox { rect: brand_r, id: HitId::Nav(Page::Devices) });

        // Top-right compact Settings & Diagnostics icon buttons (always reachable)
        let diag_r = RectF::new(w - 220.0, 11.0, 34.0, 30.0);
        let d_act = self.page == Page::Diagnostics;
        let d_hov = self.hover_id == Some(HitId::Nav(Page::Diagnostics));
        if d_act || d_hov {
            self.fill_card(&rt, &br, diag_r, 8.0, if d_act { rgba(245, 190, 72, 0.20) } else { rgba(255, 255, 255, 0.09) }, if d_act { rgba(245, 190, 72, 0.42) } else { rgba(255, 255, 255, 0.16) });
        }
        self.draw_glyph(&rt, &br, IconGlyph::Gauge, diag_r.x + 17.0, diag_r.y + 15.0, 15.0, rgba(245, 190, 72, if d_act { 1.0 } else { 0.88 }));
        if d_hov { self.hover_tooltip = Some(("Diagnostics", diag_r)); }
        self.hit_boxes.push(HitBox { rect: diag_r, id: HitId::Nav(Page::Diagnostics) });

        let set_r = RectF::new(w - 180.0, 11.0, 34.0, 30.0);
        let s_act = self.page == Page::Settings;
        self.draw_icon_button(&rt, &br, set_r, IconGlyph::Gear, if s_act { 1 } else { 0 }, HitId::Nav(Page::Settings), "Settings");

        // Floating frameless caption buttons (- □ ×) directly on top bar
        let zoomed = unsafe { IsZoomed(self.hwnd) }.as_bool();
        for (bx, id, kind) in [(w - 134.0, HitId::CapMin, 0), (w - 90.0, HitId::CapMax, 1), (w - 46.0, HitId::CapClose, 2)] {
            let r = RectF::new(bx, 11.0, 40.0, 30.0);
            let hov = self.hover_id == Some(id);
            if hov {
                self.fill_rr(&rt, &br, r, 6.0, if kind == 2 { rgba(210, 48, 72, 0.85) } else { rgba(255, 255, 255, 0.12) });
            }
            let fg = rgba(242, 246, 252, if hov { 1.0 } else { 0.82 });
            let cx = bx + 20.0;
            let cy = 26.0;
            unsafe {
                br.SetColor(&fg);
                match kind {
                    0 => rt.DrawLine(D2D_POINT_2F { X: cx - 5.5, Y: cy }, D2D_POINT_2F { X: cx + 5.5, Y: cy }, &br, 1.3, None),
                    1 if !zoomed => rt.DrawRectangle(&RectF::new(cx - 5.0, cy - 5.0, 10.0, 10.0).r(), &br, 1.2, None),
                    1 => {
                        rt.DrawRectangle(&RectF::new(cx - 5.5, cy - 3.0, 8.0, 8.0).r(), &br, 1.2, None);
                        rt.DrawRectangle(&RectF::new(cx - 2.5, cy - 6.0, 8.0, 8.0).r(), &br, 1.1, None);
                    }
                    _ => {
                        rt.DrawLine(D2D_POINT_2F { X: cx - 4.8, Y: cy - 4.8 }, D2D_POINT_2F { X: cx + 4.8, Y: cy + 4.8 }, &br, 1.3, self.round_stroke.as_ref());
                        rt.DrawLine(D2D_POINT_2F { X: cx + 4.8, Y: cy - 4.8 }, D2D_POINT_2F { X: cx - 4.8, Y: cy + 4.8 }, &br, 1.3, self.round_stroke.as_ref());
                    }
                }
            }
            self.hit_boxes.push(HitBox { rect: r, id });
        }

        // Full-width content canvas
        let area = RectF::new(40.0, TOPBAR_H + 24.0, (w - 80.0).max(400.0), (h - TOPBAR_H - 44.0).max(300.0));

        match self.page {
            Page::Devices => {
                if !self.in_profile {
                    self.render_profiles_home(&rt, &br, area, &st, &zones);
                } else if self.editing_zone && self.selected_zone.is_some() {
                    self.render_zone_editor(&rt, &br, area, &st, &ctrls, &zones, &frames, &prog, &tel);
                } else {
                    self.render_devices_page(&rt, &br, area, &st, &ctrls, &zones, uncfg.len(), &frames);
                }
            }
            Page::Settings => self.render_settings_page(&rt, &br, area, &st),
            Page::Diagnostics => self.render_diagnostics_page(&rt, &br, area, &ctrls, &zones),
        }

        self.render_discovery_overlay(&rt, &br, &st, &ctrls, &zones);
        self.render_new_profile_overlay(&rt, &br);
        self.render_changelog_overlay(&rt, &br);
        self.render_wizard_overlay(&rt, &br);
        self.render_dropdown_overlay(&rt, &br);
        self.render_tooltip_overlay(&rt, &br);

        unsafe { rt.EndDraw(None, None).is_ok() }
    }

    fn draw_page_header(
        &mut self,
        rt: &ID2D1RenderTarget,
        br: &ID2D1SolidColorBrush,
        area: RectF,
        title: &str,
        subtitle: &str,
        show_actions: bool,
    ) -> f32 {
        let back_r = RectF::new(area.x, area.y + 8.0, 38.0, 38.0);
        let bhov = self.hover_id == Some(HitId::BackFromSubpage);
        self.fill_card(rt, br, back_r, 10.0, if bhov { rgba(255, 255, 255, 0.14) } else { rgba(255, 255, 255, 0.06) }, rgba(255, 255, 255, if bhov { 0.24 } else { 0.12 }));
        unsafe {
            br.SetColor(&c4(TEXT_PRIMARY));
            let (cx, cy) = (back_r.x + 19.0, back_r.y + 19.0);
            rt.DrawLine(D2D_POINT_2F { X: cx + 3.0, Y: cy - 6.0 }, D2D_POINT_2F { X: cx - 3.5, Y: cy }, br, 2.0, self.round_stroke.as_ref());
            rt.DrawLine(D2D_POINT_2F { X: cx - 3.5, Y: cy }, D2D_POINT_2F { X: cx + 3.0, Y: cy + 6.0 }, br, 2.0, self.round_stroke.as_ref());
        }
        if bhov { self.hover_tooltip = Some(("Back", back_r)); }
        self.hit_boxes.push(HitBox { rect: back_r, id: HitId::BackFromSubpage });

        self.draw_text(rt, br, title, &self.fonts.h1, RectF::new(area.x + 52.0, area.y, area.w - 282.0, 36.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, subtitle, &self.fonts.body, RectF::new(area.x + 52.0, area.y + 38.0, area.w - 282.0, 22.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        if show_actions {
            self.draw_glass_button(rt, br, RectF::new(area.x + area.w - 196.0, area.y + 4.0, 108.0, 32.0), "Discover", 0, HitId::StartDiscoveryBtn);
            self.draw_glass_button(rt, br, RectF::new(area.x + area.w - 80.0, area.y + 4.0, 80.0, 32.0), "All off", 2, HitId::HeaderAllOff);
        }
        area.y + 74.0
    }

    // --- Home: Profiles (0 = calm welcome, 1 = hero card, 2+ = grid) ---
    fn render_profiles_home(
        &mut self,
        rt: &ID2D1RenderTarget,
        br: &ID2D1SolidColorBrush,
        area: RectF,
        st: &StateFileModel,
        zones: &[ZoneInfo],
    ) {
        let profiles = self.engine.user_profile_names();
        self.profile_list_names = profiles.clone();

        if profiles.is_empty() {
            let cx = area.x + area.w * 0.5;
            let cy = area.y + (area.h - 24.0) * 0.44;
            self.draw_radial_glow(rt, cx, cy - 66.0, 150.0, 110.0, RgbColor::new(56, 189, 248), 0.14);
            self.draw_radial_glow(rt, cx + 28.0, cy - 52.0, 130.0, 96.0, RgbColor::new(168, 85, 247), 0.11);
            if let Some(bmp) = &self.logo_bmp {
                let lr = RectF::new(cx - 38.0, cy - 104.0, 76.0, 76.0);
                unsafe { rt.DrawBitmap(bmp, Some(&lr.r()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None); }
            }
            self.draw_text(rt, br, "Create your first profile", &self.fonts.h1, RectF::new(area.x + 40.0, cy - 10.0, area.w - 80.0, 38.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_CENTER);
            let sub = if zones.is_empty() {
                "Scan USB HID, GPU I2C and optional OpenRGB devices to build your first profile."
            } else {
                "Set up your discovered RGB devices and save them as your first profile."
            };
            self.draw_text(rt, br, sub, &self.fonts.body, RectF::new(area.x + 60.0, cy + 32.0, area.w - 120.0, 24.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_CENTER);
            let btn_lbl = if zones.is_empty() { "Scan for devices" } else { "Configure first profile" };
            self.draw_glass_button(rt, br, RectF::new(cx - 114.0, cy + 74.0, 228.0, 42.0), btn_lbl, 1, HitId::StartDiscoveryBtn);
            let br_lbl = if st.openrgb_bridge_enabled { "OpenRGB bridge: On" } else { "OpenRGB bridge" };
            self.draw_glass_button(rt, br, RectF::new(cx - 166.0, cy + 132.0, 162.0, 30.0), br_lbl, 0, HitId::EnableOpenRgbQuickBtn);
            self.draw_glass_button(rt, br, RectF::new(cx + 8.0, cy + 132.0, 158.0, 30.0), "Compatibility", 0, HitId::OpenDiagBtn);
            return;
        }

        self.draw_text(rt, br, "Profiles", &self.fonts.h1, RectF::new(area.x, area.y, area.w - 280.0, 36.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        let sub = if profiles.len() == 1 {
            "Select your profile to configure devices, effects and progress bars.".to_string()
        } else {
            format!("{} profiles - activate, deactivate or open one to configure.", profiles.len())
        };
        self.draw_text(rt, br, &sub, &self.fonts.body, RectF::new(area.x, area.y + 38.0, area.w - 280.0, 22.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_glass_button(rt, br, RectF::new(area.x + area.w - 266.0, area.y + 4.0, 126.0, 34.0), "+ New profile", 1, HitId::NewProfileBtn);
        self.draw_glass_button(rt, br, RectF::new(area.x + area.w - 130.0, area.y + 4.0, 130.0, 34.0), "Discover", 0, HitId::StartDiscoveryBtn);

        let y0 = area.y + 84.0;
        let clip_r = RectF::new(area.x - 4.0, y0 - 2.0, area.w + 8.0, area.y + area.h - y0 + 16.0);
        unsafe { rt.PushAxisAlignedClip(&clip_r.r(), windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
        let sy = y0 - self.scroll_y;

        if profiles.len() == 1 {
            let name = &profiles[0];
            let is_active = st.lighting_enabled && st.active_profile_name.as_deref() == Some(name.as_str());
            let cw = area.w.min(600.0);
            let card = RectF::new(area.x + (area.w - cw) * 0.5, sy + 72.0, cw, 136.0);
            let hov = self.hover_id == Some(HitId::ProfileCard(0));
            let bd = if is_active { rgba(96, 165, 250, 0.45) } else if hov { c4(GLASS_BORDER_HOV) } else { c4(GLASS_BORDER) };
            self.fill_card(rt, br, card, 14.0, if hov { c4(GLASS_CARD_HOV) } else { c4(GLASS_CARD) }, bd);
            self.hit_boxes.push(HitBox { rect: card, id: HitId::ProfileCard(0) });

            self.draw_text(rt, br, name, &self.fonts.h1, RectF::new(card.x + 26.0, card.y + 20.0, card.w - 200.0, 34.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
            let pill = RectF::new(card.x + 26.0, card.y + 60.0, 70.0, 20.0);
            self.fill_rr(rt, br, pill, 10.0, if is_active { rgba(52, 211, 153, 0.22) } else { rgba(255, 255, 255, 0.08) });
            self.draw_text(rt, br, if is_active { "Active" } else { "Inactive" }, &self.fonts.small_semi, pill, if is_active { rgba(167, 243, 208, 1.0) } else { c4(TEXT_SUB) }, DWRITE_TEXT_ALIGNMENT_CENTER);
            self.draw_text(rt, br, &format!("{} zone(s)  •  Click to configure", zones.len()), &self.fonts.small, RectF::new(pill.x + pill.w + 10.0, card.y + 60.0, 240.0, 20.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_LEADING);

            self.draw_icon_button(rt, br, RectF::new(card.x + card.w - 104.0, card.y + 24.0, 28.0, 26.0), IconGlyph::Copy, 0, HitId::ProfileDupBtn(0), "Duplicate profile");
            self.draw_toggle(rt, br, card.x + card.w - 68.0, card.y + 26.0, is_active, HitId::ProfileToggle(0));

            let cols = self.engine.profile_preview_colors(name);
            let bar = RectF::new(card.x + 26.0, card.y + 98.0, card.w - 52.0, 14.0);
            self.fill_rr(rt, br, bar, 7.0, c4(RECESSED_BG));
            let sw = bar.w / cols.len().max(1) as f32;
            for (k, &col) in cols.iter().enumerate() {
                self.fill_rr(rt, br, RectF::new(bar.x + k as f32 * sw + 2.0, bar.y + 2.0, (sw - 4.0).max(6.0), 10.0), 5.0, rgb(col));
            }
            unsafe { rt.PopAxisAlignedClip(); }
            return;
        }

        let gap = 14.0;
        let cw = (area.w - gap) * 0.5;
        let ch = 104.0;
        for (i, name) in profiles.iter().enumerate() {
            let rx = area.x + (i % 2) as f32 * (cw + gap);
            let ry = sy + (i / 2) as f32 * (ch + gap);
            let card = RectF::new(rx, ry, cw, ch);
            let is_active = st.lighting_enabled && st.active_profile_name.as_deref() == Some(name.as_str());
            let hov = self.hover_id == Some(HitId::ProfileCard(i));
            let bd = if is_active { rgba(96, 165, 250, 0.45) } else if hov { c4(GLASS_BORDER_HOV) } else { c4(GLASS_BORDER) };
            self.fill_card(rt, br, card, 14.0, if hov { c4(GLASS_CARD_HOV) } else { c4(GLASS_CARD) }, bd);
            self.hit_boxes.push(HitBox { rect: card, id: HitId::ProfileCard(i) });

            self.draw_text(rt, br, name, &self.fonts.h2, RectF::new(card.x + 20.0, card.y + 14.0, card.w - 208.0, 26.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
            let pill = RectF::new(card.x + 20.0, card.y + 44.0, 64.0, 18.0);
            self.fill_rr(rt, br, pill, 9.0, if is_active { rgba(52, 211, 153, 0.22) } else { rgba(255, 255, 255, 0.08) });
            self.draw_text(rt, br, if is_active { "Active" } else { "Inactive" }, &self.fonts.small_semi, pill, if is_active { rgba(167, 243, 208, 1.0) } else { c4(TEXT_SUB) }, DWRITE_TEXT_ALIGNMENT_CENTER);

            self.draw_icon_button(rt, br, RectF::new(card.x + card.w - 126.0, card.y + 15.0, 28.0, 26.0), IconGlyph::Copy, 0, HitId::ProfileDupBtn(i), "Duplicate profile");
            self.draw_icon_button(rt, br, RectF::new(card.x + card.w - 92.0, card.y + 15.0, 28.0, 26.0), IconGlyph::Trash, 2, HitId::ProfileDelBtn(i), "Delete profile");
            self.draw_toggle(rt, br, card.x + card.w - 58.0, card.y + 17.0, is_active, HitId::ProfileToggle(i));

            let cols = self.engine.profile_preview_colors(name);
            let bar = RectF::new(card.x + 20.0, card.y + 74.0, card.w - 40.0, 12.0);
            self.fill_rr(rt, br, bar, 6.0, c4(RECESSED_BG));
            let sw = bar.w / cols.len().max(1) as f32;
            for (k, &col) in cols.iter().enumerate() {
                self.fill_rr(rt, br, RectF::new(bar.x + k as f32 * sw + 1.5, bar.y + 2.0, (sw - 3.0).max(4.0), 8.0), 4.0, rgb(col));
            }
        }

        let rows = profiles.len().div_ceil(2);
        let total_h = (rows as f32 * (ch + gap) + 16.0 + self.scroll_y) - 0.0;
        let max_scroll = (total_h - (area.y + area.h - y0)).max(0.0);
        if self.scroll_y > max_scroll { self.scroll_y = max_scroll; }
        unsafe { rt.PopAxisAlignedClip(); }
    }

    fn render_new_profile_overlay(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush) {
        let Some(name) = self.new_profile_modal.clone() else { return };
        let is_rename = self.renaming_profile.is_some();
        let full = RectF::new(0.0, 0.0, self.client_w, self.client_h);
        self.fill_rr(rt, br, full, 0.0, rgba(0, 0, 0, 0.65));
        self.hit_boxes.push(HitBox { rect: full, id: HitId::NewProfBackdrop });
        let (mw, mh) = (440.0, 196.0);
        let mx = (self.client_w - mw) * 0.5;
        let my = (self.client_h - mh) * 0.5;
        self.fill_card(rt, br, RectF::new(mx, my, mw, mh), 16.0, c4(PANEL_DARK), rgba(255, 255, 255, 0.14));
        self.draw_text(rt, br, if is_rename { "Rename profile" } else { "New profile" }, &self.fonts.h2, RectF::new(mx + 24.0, my + 18.0, mw - 48.0, 26.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, "Profile name", &self.fonts.small_semi, RectF::new(mx + 24.0, my + 58.0, mw - 48.0, 16.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        let tb = RectF::new(mx + 24.0, my + 80.0, mw - 48.0, 38.0);
        let tf = self.focused_field == Some(TextFieldKind::NewProfileName);
        self.fill_card(rt, br, tb, 8.0, c4(RECESSED_BG), if tf { rgba(96, 165, 250, 0.7) } else { rgba(255, 255, 255, 0.12) });
        let (txt, fg) = if name.is_empty() && !tf { ("e.g. Gaming, Night, Work...".into(), c4(TEXT_MUTED)) } else { (format!("{name}{}", if tf { "|" } else { "" }), c4(TEXT_PRIMARY)) };
        self.draw_text(rt, br, &txt, &self.fonts.body, RectF::new(tb.x + 12.0, tb.y, tb.w - 24.0, tb.h), fg, DWRITE_TEXT_ALIGNMENT_LEADING);
        self.hit_boxes.push(HitBox { rect: tb, id: HitId::NewProfNameBox });
        self.draw_glass_button(rt, br, RectF::new(mx + mw - 224.0, my + mh - 50.0, 92.0, 34.0), "Cancel", 0, HitId::NewProfCancelBtn);
        self.draw_glass_button(rt, br, RectF::new(mx + mw - 122.0, my + mh - 50.0, 98.0, 34.0), if is_rename { "Save" } else { "Create" }, 1, HitId::NewProfCreateBtn);
    }

    // --- Page: Devices (Inside a Profile: Master + slim bar + zones + controller details) ---
    fn render_devices_page(
        &mut self,
        rt: &ID2D1RenderTarget,
        br: &ID2D1SolidColorBrush,
        area: RectF,
        st: &StateFileModel,
        ctrls: &[crate::engine::ControllerInfo],
        zones: &[ZoneInfo],
        uncfg: usize,
        frames: &HashMap<String, Vec<RgbColor>>,
    ) {
        if (!st.has_configured_controllers || zones.is_empty()) && self.search_query.trim().is_empty() {
            let cx = area.x + area.w * 0.5;
            let cy = area.y + (area.h - 24.0) * 0.44;
            self.draw_radial_glow(rt, cx, cy - 66.0, 150.0, 110.0, RgbColor::new(56, 189, 248), 0.14);
            self.draw_radial_glow(rt, cx + 28.0, cy - 52.0, 130.0, 96.0, RgbColor::new(168, 85, 247), 0.11);
            if let Some(bmp) = &self.logo_bmp {
                let lr = RectF::new(cx - 38.0, cy - 104.0, 76.0, 76.0);
                unsafe { rt.DrawBitmap(bmp, Some(&lr.r()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None); }
            }
            self.draw_text(rt, br, "Discover your RGB devices", &self.fonts.h1, RectF::new(area.x + 40.0, cy - 10.0, area.w - 80.0, 38.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_CENTER);
            let sub = if zones.is_empty() && st.has_configured_controllers {
                "No compatible controller is active yet. Scan again or enable the optional OpenRGB bridge."
            } else {
                "Scan USB HID, GPU I2C and optional OpenRGB devices to configure each RGB zone."
            };
            self.draw_text(rt, br, sub, &self.fonts.body, RectF::new(area.x + 60.0, cy + 32.0, area.w - 120.0, 24.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_CENTER);
            self.draw_glass_button(rt, br, RectF::new(cx - 108.0, cy + 74.0, 216.0, 42.0), "Scan for devices", 1, HitId::StartDiscoveryBtn);
            let br_lbl = if st.openrgb_bridge_enabled { "OpenRGB bridge: On" } else { "OpenRGB bridge" };
            self.draw_glass_button(rt, br, RectF::new(cx - 166.0, cy + 132.0, 162.0, 30.0), br_lbl, 0, HitId::EnableOpenRgbQuickBtn);
            self.draw_glass_button(rt, br, RectF::new(cx + 8.0, cy + 132.0, 158.0, 30.0), "Compatibility", 0, HitId::OpenDiagBtn);
            return;
        }

        // Crisp pill back button aligned with profile title + Rename button
        let back_r = RectF::new(area.x, area.y + 8.0, 38.0, 38.0);
        let bhov = self.hover_id == Some(HitId::BackToProfiles);
        self.fill_card(rt, br, back_r, 10.0, if bhov { rgba(255, 255, 255, 0.14) } else { rgba(255, 255, 255, 0.06) }, rgba(255, 255, 255, if bhov { 0.24 } else { 0.12 }));
        unsafe {
            br.SetColor(&c4(TEXT_PRIMARY));
            let (cx, cy) = (back_r.x + 19.0, back_r.y + 19.0);
            rt.DrawLine(D2D_POINT_2F { X: cx + 3.0, Y: cy - 6.0 }, D2D_POINT_2F { X: cx - 3.5, Y: cy }, br, 2.0, self.round_stroke.as_ref());
            rt.DrawLine(D2D_POINT_2F { X: cx - 3.5, Y: cy }, D2D_POINT_2F { X: cx + 3.0, Y: cy + 6.0 }, br, 2.0, self.round_stroke.as_ref());
        }
        if bhov { self.hover_tooltip = Some(("Back to profiles", back_r)); }
        self.hit_boxes.push(HitBox { rect: back_r, id: HitId::BackToProfiles });

        let sys = self.engine.sys_info();
        let prof_title = st.active_profile_name.clone().unwrap_or_else(|| "Devices".into());
        let sub = format!("{}  •  {}", sys.motherboard_name, sys.gpu_name);
        self.draw_text(rt, br, &prof_title, &self.fonts.h1, RectF::new(area.x + 52.0, area.y, area.w - 360.0, 36.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, &sub, &self.fonts.body, RectF::new(area.x + 52.0, area.y + 36.0, area.w - 360.0, 22.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        if st.active_profile_name.is_some() {
            self.draw_icon_button(rt, br, RectF::new(area.x + area.w - 118.0, area.y + 10.0, 34.0, 32.0), IconGlyph::Edit, 0, HitId::RenameActiveProfileBtn, "Rename profile");
        }
        self.draw_icon_button(rt, br, RectF::new(area.x + area.w - 76.0, area.y + 10.0, 34.0, 32.0), IconGlyph::Search, 0, HitId::StartDiscoveryBtn, "Discover devices");
        self.draw_icon_button(rt, br, RectF::new(area.x + area.w - 34.0, area.y + 10.0, 34.0, 32.0), IconGlyph::Power, 2, HitId::HeaderAllOff, "Turn all off");
        let y0 = area.y + 72.0;

        let clip_r = RectF::new(area.x - 4.0, y0 - 2.0, area.w + 8.0, area.y + area.h - y0 + 16.0);
        unsafe { rt.PushAxisAlignedClip(&clip_r.r(), windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }

        let mut cy = y0 - self.scroll_y;
        self.draw_setting_row_card(rt, br, RectF::new(area.x, cy, area.w, 60.0), RgbColor::new(46, 140, 247), IconGlyph::Power, "Master lighting", "Turn all configured RGB lighting on or off.", st.lighting_enabled, HitId::LightingMasterToggle);
        cy += 72.0;

        // Slim global theme & all-devices effect bar
        let bar = RectF::new(area.x, cy, area.w, 52.0);
        self.fill_card(rt, br, bar, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
        let sel_p = self.selected_preset.clone();
        let pcol = self.engine.preset_preview_color(&sel_p);
        let pcombo = RectF::new(bar.x + 14.0, bar.y + 9.0, 236.0, 34.0);
        self.draw_combo(rt, br, pcombo, &format!("     {sel_p}"), HitId::PresetCombo);
        self.fill_card(rt, br, RectF::new(pcombo.x + 10.0, pcombo.y + 10.0, 14.0, 14.0), 4.0, rgb(pcol), rgba(255, 255, 255, 0.35));
        self.draw_glass_button(rt, br, RectF::new(pcombo.x + pcombo.w + 8.0, bar.y + 9.0, 96.0, 34.0), "Apply theme", 1, HitId::LoadPresetBtn);

        let ecombo = RectF::new(bar.x + bar.w - 344.0, bar.y + 9.0, 218.0, 34.0);
        self.draw_combo(rt, br, ecombo, self.global_effect.label(), HitId::GlobalEffectCombo);
        self.draw_glass_button(rt, br, RectF::new(ecombo.x + ecombo.w + 8.0, bar.y + 9.0, 104.0, 34.0), "Apply to all", 0, HitId::ApplyGlobalEffectBtn);
        cy += 64.0;

        if let Some(err_ctrl) = ctrls.iter().find(|c| c.last_error.is_some()) {
            let er = RectF::new(area.x, cy, area.w, 50.0);
            self.fill_card(rt, br, er, 12.0, rgba(225, 65, 92, 0.14), rgba(255, 120, 145, 0.42));
            let emsg = format!(
                "Write failed on {} - {}",
                err_ctrl.name,
                err_ctrl.last_error.as_deref().unwrap_or("unknown error")
            );
            self.draw_text(rt, br, &emsg, &self.fonts.small_semi, RectF::new(er.x + 18.0, er.y, er.w - 178.0, er.h), rgba(255, 224, 230, 0.98), DWRITE_TEXT_ALIGNMENT_LEADING);
            self.draw_glass_button(rt, br, RectF::new(er.x + er.w - 150.0, er.y + 10.0, 134.0, 30.0), "View diagnostics", 2, HitId::OpenDiagBtn);
            cy += 62.0;
        } else if st.lighting_enabled && !zones.is_empty() && self.engine.all_zones_off() && !st.auto_case_progress_overlay && !st.telemetry_enabled {
            let wr = RectF::new(area.x, cy, area.w, 48.0);
            self.fill_card(rt, br, wr, 12.0, rgba(245, 190, 72, 0.10), rgba(245, 190, 72, 0.30));
            self.draw_text(rt, br, "Master lighting is on, but all zones are set to Off.", &self.fonts.body_semi, RectF::new(wr.x + 18.0, wr.y, wr.w - 166.0, wr.h), rgba(254, 243, 199, 0.96), DWRITE_TEXT_ALIGNMENT_LEADING);
            self.draw_glass_button(rt, br, RectF::new(wr.x + wr.w - 138.0, wr.y + 9.0, 122.0, 30.0), "Apply theme", 1, HitId::LoadPresetBtn);
            cy += 60.0;
        }

        let update_avail = self.update_state.lock().ok().and_then(|u| u.available.clone());
        if let Some(upd) = update_avail {
            let ur = RectF::new(area.x, cy, area.w, 46.0);
            self.fill_card(rt, br, ur, 12.0, rgba(52, 211, 153, 0.12), rgba(74, 222, 128, 0.42));
            let msg = format!("Update available: SpiderRGB v{} (current v{})", upd.version, env!("CARGO_PKG_VERSION"));
            self.draw_text(rt, br, &msg, &self.fonts.body_semi, RectF::new(ur.x + 18.0, ur.y, ur.w - 190.0, ur.h), rgba(167, 243, 208, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING);
            self.draw_glass_button(rt, br, RectF::new(ur.x + ur.w - 160.0, ur.y + 8.0, 144.0, 30.0), "Update & restart", 1, HitId::ApplyUpdateBtn);
            cy += 58.0;
        }

        let cfg_status = self.engine.config_load_status();
        if matches!(cfg_status, crate::engine::ConfigLoadStatus::Invalid | crate::engine::ConfigLoadStatus::RecoveredFromBackup) {
            let br_r = RectF::new(area.x, cy, area.w, 48.0);
            self.fill_card(rt, br, br_r, 12.0, rgba(225, 65, 92, 0.12), rgba(255, 140, 160, 0.34));
            let msg = if cfg_status == crate::engine::ConfigLoadStatus::RecoveredFromBackup {
                "Config file was invalid - recovered from last backup."
            } else {
                "Saved config could not be read. Reset or restore backup."
            };
            self.draw_text(rt, br, msg, &self.fonts.body_semi, RectF::new(br_r.x + 18.0, br_r.y, br_r.w - 270.0, br_r.h), rgba(255, 228, 232, 0.96), DWRITE_TEXT_ALIGNMENT_LEADING);
            if self.engine.backup_exists() {
                self.draw_glass_button(rt, br, RectF::new(br_r.x + br_r.w - 246.0, br_r.y + 9.0, 126.0, 30.0), "Restore backup", 0, HitId::RestoreBackupBtn);
            }
            self.draw_glass_button(rt, br, RectF::new(br_r.x + br_r.w - 112.0, br_r.y + 9.0, 96.0, 30.0), "Reset", 2, HitId::ResetConfigBtn);
            cy += 60.0;
        } else if let Some((notice, ok)) = self.engine.last_notice() {
            let nr = RectF::new(area.x, cy, area.w, 42.0);
            let (bg, bd, fg) = if ok {
                (rgba(52, 211, 153, 0.10), rgba(52, 211, 153, 0.28), rgba(167, 243, 208, 1.0))
            } else {
                (rgba(245, 190, 72, 0.10), rgba(245, 190, 72, 0.28), rgba(254, 243, 199, 1.0))
            };
            self.fill_card(rt, br, nr, 10.0, bg, bd);
            self.draw_text(rt, br, &notice, &self.fonts.small_semi, RectF::new(nr.x + 16.0, nr.y, nr.w - 110.0, nr.h), fg, DWRITE_TEXT_ALIGNMENT_LEADING);
            self.draw_glass_button(rt, br, RectF::new(nr.x + nr.w - 86.0, nr.y + 7.0, 72.0, 28.0), "Dismiss", 0, HitId::NoticeDismissBtn);
            cy += 54.0;
        }

        let pending_new = self.engine.pending_new_controllers();
        for (idx, (_, cname)) in pending_new.iter().enumerate() {
            let pr = RectF::new(area.x, cy, area.w, 48.0);
            self.fill_card(rt, br, pr, 12.0, rgba(56, 139, 253, 0.12), rgba(96, 165, 250, 0.36));
            self.draw_text(rt, br, &format!("New controller detected: {cname}"), &self.fonts.body_semi, RectF::new(pr.x + 18.0, pr.y, pr.w - 252.0, pr.h), rgba(219, 234, 254, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING);
            self.draw_glass_button(rt, br, RectF::new(pr.x + pr.w - 224.0, pr.y + 9.0, 88.0, 30.0), "Enable", 1, HitId::NewCtrlEnableBtn(idx));
            self.draw_glass_button(rt, br, RectF::new(pr.x + pr.w - 128.0, pr.y + 9.0, 112.0, 30.0), "Keep off", 0, HitId::NewCtrlKeepOffBtn(idx));
            cy += 60.0;
        }

        if uncfg > 0 {
            let setup_r = RectF::new(area.x, cy, area.w, 48.0);
            self.fill_card(rt, br, setup_r, 12.0, rgba(245, 190, 72, 0.10), rgba(245, 190, 72, 0.28));
            self.draw_text(rt, br, &format!("{uncfg} passive motherboard header(s) need model or LED count setup."), &self.fonts.body_semi, RectF::new(setup_r.x + 18.0, setup_r.y, setup_r.w - 166.0, setup_r.h), rgba(254, 243, 199, 0.96), DWRITE_TEXT_ALIGNMENT_LEADING);
            self.draw_glass_button(rt, br, RectF::new(setup_r.x + setup_r.w - 138.0, setup_r.y + 9.0, 122.0, 30.0), "Setup headers", 1, HitId::TileWizard);
            cy += 62.0;
        }

        let gap = 12.0;
        let cw = (area.w - gap) * 0.5;
        let q = self.search_query.trim();

        if zones.is_empty() {
            let empty = RectF::new(area.x, cy, area.w, 138.0);
            self.fill_card(rt, br, empty, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
            self.draw_text(rt, br, "No compatible RGB controller is ready yet.", &self.fonts.h2, RectF::new(empty.x + 24.0, empty.y + 20.0, empty.w - 48.0, 24.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
            self.draw_text(rt, br, "Scan USB/GPU natively, enable the optional OpenRGB SDK bridge for 500+ devices, or export a diagnostic report.", &self.fonts.body, RectF::new(empty.x + 24.0, empty.y + 46.0, empty.w - 48.0, 34.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
            self.draw_glass_button(rt, br, RectF::new(empty.x + 24.0, empty.y + 90.0, 112.0, 32.0), "Scan again", 1, HitId::HeaderRescan);
            let br_lbl = if st.openrgb_bridge_enabled { "Rescan OpenRGB" } else { "Enable OpenRGB bridge" };
            self.draw_glass_button(rt, br, RectF::new(empty.x + 144.0, empty.y + 90.0, 192.0, 32.0), br_lbl, 0, HitId::EnableOpenRgbQuickBtn);
            self.draw_glass_button(rt, br, RectF::new(empty.x + 344.0, empty.y + 90.0, 148.0, 32.0), "Compatibility", 0, HitId::OpenDiagBtn);
            self.draw_glass_button(rt, br, RectF::new(empty.x + 500.0, empty.y + 90.0, 152.0, 32.0), "Export report", 0, HitId::ExportDiagBtn);
            cy += 154.0;
        } else {
            let ch = 84.0;
            let mut shown = 0usize;
            for (i, z) in zones.iter().enumerate() {
                if !q.is_empty() && !contains_ci(&z.name, q) && !contains_ci(&z.subtitle, q) {
                    continue;
                }
                let rx = area.x + (shown % 2) as f32 * (cw + gap);
                let ry = cy + (shown / 2) as f32 * (ch + gap);
                shown += 1;

                let card = RectF::new(rx, ry, cw, ch);
                let hov = self.hover_id == Some(HitId::ZoneCard(i));
                self.fill_card(rt, br, card, 12.0, if hov { c4(GLASS_CARD_HOV) } else { c4(GLASS_CARD) }, if hov { c4(GLASS_BORDER_HOV) } else { c4(GLASS_BORDER) });

                let (glyph, bcol) = zone_glyph(z.kind);
                self.draw_icon_badge(rt, br, card.x + 16.0, card.y + 13.0, 34.0, bcol, glyph);
                self.draw_text(rt, br, &z.name, &self.fonts.card_title, RectF::new(card.x + 62.0, card.y + 10.0, card.w - 138.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
                let mode_lbl = if !st.lighting_enabled {
                    "Off"
                } else {
                    let eff = st.components.get(&z.id).map(|c| c.mode).unwrap_or(EffectType::Off);
                    ZoneMasterMode::from_state(st, &z.id, eff).label()
                };
                self.draw_text(rt, br, &format!("{}  •  {} LED{}", mode_lbl, z.led_count, if z.led_count == 1 { "" } else { "s" }), &self.fonts.small, RectF::new(card.x + 62.0, card.y + 29.0, card.w - 138.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);

                let leds = frames.get(&z.id).map(Vec::as_slice).unwrap_or(&[]);
                let strip_r = RectF::new(card.x + 16.0, card.y + 60.0, card.w - 32.0, 10.0);
                self.fill_rr(rt, br, strip_r, 5.0, c4(RECESSED_BG));
                let n = leds.len().max(1);
                let sw = strip_r.w / n as f32;
                for k in 0..n {
                    let lc = leds.get(k).copied().unwrap_or(RgbColor::BLACK);
                    let lit = (lc.r as u32 + lc.g as u32 + lc.b as u32) > 12;
                    let seg = RectF::new(strip_r.x + k as f32 * sw + 1.0, strip_r.y + 1.5, (sw - 2.0).max(2.0), 7.0);
                    self.fill_rr(rt, br, seg, 3.0, if lit { rgb(lc) } else { rgba(255, 255, 255, 0.06) });
                }

                if z.is_passive_header && !z.configured {
                    let pr = RectF::new(card.x + card.w - 68.0, card.y + 12.0, 52.0, 20.0);
                    self.fill_rr(rt, br, pr, 10.0, rgba(245, 190, 72, 0.24));
                    self.draw_text(rt, br, "Setup", &self.fonts.small_semi, pr, rgba(254, 243, 199, 1.0), DWRITE_TEXT_ALIGNMENT_CENTER);
                }
                self.hit_boxes.push(HitBox { rect: card, id: HitId::ZoneCard(i) });
            }
            if shown > 0 {
                let rows = shown.div_ceil(2);
                cy += rows as f32 * (ch + gap) + 12.0;
            }
        }

        self.draw_text(rt, br, "CONTROLLERS", &self.fonts.section, RectF::new(area.x + 2.0, cy + 4.0, 180.0, 22.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_LEADING);
        let cfg_lbl = if uncfg > 0 { format!("Configure headers ({uncfg})") } else { "Configure headers".into() };
        self.draw_glass_button(rt, br, RectF::new(area.x + area.w - 294.0, cy, 158.0, 28.0), &cfg_lbl, 0, HitId::ConfigureHeadersBtn);
        self.draw_glass_button(rt, br, RectF::new(area.x + area.w - 128.0, cy, 128.0, 28.0), "Show hidden", 0, HitId::ShowHiddenBtn);
        cy += 38.0;

        if ctrls.is_empty() {
            let e = RectF::new(area.x, cy, area.w, 56.0);
            self.fill_card(rt, br, e, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
            self.draw_text(rt, br, "No USB, HID++ or NvAPI controllers active.", &self.fonts.small, e, c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_CENTER);
            cy += 64.0;
        } else {
            let ch = 64.0;
            for (i, c) in ctrls.iter().enumerate() {
                let rx = area.x + (i % 2) as f32 * (cw + gap);
                let ry = cy + (i / 2) as f32 * (ch + gap);
                let cr = RectF::new(rx, ry, cw, ch);
                self.fill_card(rt, br, cr, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                let badge_col = if !c.enabled { RgbColor::new(92, 104, 124) } else if c.needs_setup { RgbColor::new(245, 190, 72) } else { RgbColor::new(52, 195, 118) };
                self.draw_icon_badge(rt, br, cr.x + 14.0, cr.y + 16.0, 32.0, badge_col, IconGlyph::Usb);
                self.draw_text(rt, br, &c.name, &self.fonts.body_semi, RectF::new(cr.x + 56.0, cr.y + 10.0, cr.w - 186.0, 19.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
                let state_lbl = if c.last_error.is_some() {
                    "Error"
                } else if !c.enabled {
                    "Disabled"
                } else if c.needs_setup {
                    "Needs setup"
                } else {
                    "Ready"
                };
                let sub_txt = format!("{}  •  {}  •  {}/{} cfg", state_lbl, c.compatibility.label(), c.configured_zones, c.zone_count);
                self.draw_text(rt, br, &sub_txt, &self.fonts.small, RectF::new(cr.x + 56.0, cr.y + 32.0, cr.w - 186.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_icon_button(rt, br, RectF::new(cr.x + cr.w - 94.0, cr.y + 18.0, 30.0, 28.0), IconGlyph::Info, 0, HitId::ControllerDetailsBtn(i), "Controller details");
                self.draw_toggle(rt, br, cr.x + cr.w - 56.0, cr.y + 21.0, c.enabled, HitId::ControllerToggle(i));
            }
            let crows = ctrls.len().div_ceil(2);
            cy += crows as f32 * (ch + gap);

            if let Some(exp_id) = &self.expanded_controller
                && let Some(cd) = ctrls.iter().find(|x| &x.id == exp_id)
            {
                let dr = RectF::new(area.x, cy + 2.0, area.w, 60.0);
                self.fill_card(rt, br, dr, 10.0, c4(RECESSED_BG), rgba(96, 165, 250, 0.24));
                let err_txt = cd.last_error.as_deref().unwrap_or("None");
                let info_txt = format!(
                    "ID: {}  •  Driver: {}  •  Status: {}\nCaps: {}  •  Compat: {}  •  Last error: {}",
                    cd.id, cd.driver_family, cd.detail, cd.capabilities.summary(), cd.compatibility.label(), err_txt
                );
                self.draw_text(rt, br, &info_txt, &self.fonts.small, RectF::new(dr.x + 16.0, dr.y, dr.w - 32.0, dr.h), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                cy += 72.0;
            }
        }

        let total_h = (cy + self.scroll_y) - y0;
        let max_scroll = (total_h - (area.y + area.h - y0)).max(0.0);
        if self.scroll_y > max_scroll { self.scroll_y = max_scroll; }

        unsafe { rt.PopAxisAlignedClip(); }
    }

    // --- Zero-scroll Master Mode Zone Editor ---
    fn render_zone_editor(
        &mut self,
        rt: &ID2D1RenderTarget,
        br: &ID2D1SolidColorBrush,
        area: RectF,
        st: &StateFileModel,
        ctrls: &[crate::engine::ControllerInfo],
        zones: &[ZoneInfo],
        frames: &HashMap<String, Vec<RgbColor>>,
        prog: &crate::progress::ProgressSnapshot,
        tel: &crate::system_monitor::SystemTelemetrySnapshot,
    ) {
        let Some(sel_id) = self.selected_zone.clone() else { return };
        let Some(z) = zones.iter().find(|x| x.id == sel_id) else { return };
        let cfg = st.components.get(&sel_id).cloned().unwrap_or_default();
        let master = ZoneMasterMode::from_state(st, &sel_id, cfg.mode);
        let can_flash_save = ctrls.iter().any(|c| c.id == z.controller_id && c.capabilities.flash_save);
        let is_alert_zone = st.gpu_thermal_alert_on_ring && st.thermal_alert_zone_id.as_deref() == Some(sel_id.as_str());

        // Fixed pill Back button + Title header
        let back_r = RectF::new(area.x, area.y + 8.0, 38.0, 38.0);
        let bhov = self.hover_id == Some(HitId::BackToDevices);
        self.fill_card(rt, br, back_r, 10.0, if bhov { rgba(255, 255, 255, 0.14) } else { rgba(255, 255, 255, 0.06) }, rgba(255, 255, 255, if bhov { 0.24 } else { 0.12 }));
        unsafe {
            br.SetColor(&c4(TEXT_PRIMARY));
            let (cx, cy) = (back_r.x + 19.0, back_r.y + 19.0);
            rt.DrawLine(D2D_POINT_2F { X: cx + 3.0, Y: cy - 6.0 }, D2D_POINT_2F { X: cx - 3.5, Y: cy }, br, 2.0, self.round_stroke.as_ref());
            rt.DrawLine(D2D_POINT_2F { X: cx - 3.5, Y: cy }, D2D_POINT_2F { X: cx + 3.0, Y: cy + 6.0 }, br, 2.0, self.round_stroke.as_ref());
        }
        if bhov { self.hover_tooltip = Some(("Back to devices", back_r)); }
        self.hit_boxes.push(HitBox { rect: back_r, id: HitId::BackToDevices });

        self.draw_text(rt, br, &z.name, &self.fonts.h1, RectF::new(area.x + 52.0, area.y, area.w - 300.0, 36.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, &z.subtitle, &self.fonts.body, RectF::new(area.x + 52.0, area.y + 36.0, area.w - 300.0, 20.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);

        if z.is_passive_header {
            self.draw_icon_button(rt, br, RectF::new(area.x + area.w - 210.0, area.y + 11.0, 34.0, 32.0), IconGlyph::Gear, 0, HitId::SetupSelectedZoneBtn, "Setup header");
        }
        if self.engine.can_undo() {
            self.draw_icon_button(rt, br, RectF::new(area.x + area.w - 168.0, area.y + 11.0, 34.0, 32.0), IconGlyph::Undo, 0, HitId::UndoBtn, "Undo");
        }
        self.draw_icon_button(rt, br, RectF::new(area.x + area.w - 126.0, area.y + 11.0, 34.0, 32.0), IconGlyph::Reset, 2, HitId::ZoneResetBtn, "Reset zone");
        self.draw_icon_button(rt, br, RectF::new(area.x + area.w - 84.0, area.y + 11.0, 34.0, 32.0), IconGlyph::Copy, 1, HitId::CopyToAllBtn, "Copy to all zones");
        self.draw_toggle(rt, br, area.x + area.w - 42.0, area.y + 16.0, master != ZoneMasterMode::Off, HitId::ZonePowerToggle);

        let y0 = area.y + 70.0;
        // Large Interactive LED Visualizer Card (click/drag to paint in Custom mode!)
        let vis = RectF::new(area.x, y0, area.w, 146.0);
        self.fill_card(rt, br, vis, 12.0, c4(RECESSED_BG), c4(GLASS_BORDER));
        let leds = frames.get(&z.id).map(Vec::as_slice).unwrap_or(&[]);
        let body = RectF::new(vis.x + 28.0, vis.y + 20.0, vis.w - 56.0, vis.h - 40.0);
        let cx = body.x + body.w * 0.5;
        let cy = body.y + body.h * 0.5;

        if z.kind == ZoneKind::Ring && z.led_count > 1 {
            let rad = (body.h * 0.42).clamp(32.0, 54.0);
            let dr = ((2.0 * PI * rad / z.led_count as f32) * 0.36).clamp(5.0, 10.0);
            for i in 0..z.led_count {
                let a = -PI / 2.0 + i as f32 * 2.0 * PI / z.led_count as f32;
                let col = leds.get(i).copied().unwrap_or(RgbColor::BLACK);
                self.draw_paint_circle(rt, br, cx + a.cos() * rad, cy + a.sin() * rad, dr, col, &z.id, i, &z.name);
            }
        } else if z.led_count > 1 {
            let step = body.w / z.led_count as f32;
            let lw = (step * 0.72).clamp(6.0, 36.0);
            let lh = 34.0;
            for i in 0..z.led_count {
                let r = RectF::new(body.x + i as f32 * step + (step - lw) * 0.5, cy - lh * 0.5, lw, lh);
                let col = leds.get(i).copied().unwrap_or(RgbColor::BLACK);
                self.draw_paint_rect(rt, br, r, col, &z.id, i, &z.name);
            }
        } else {
            let col = leds.first().copied().unwrap_or(RgbColor::BLACK);
            if z.kind == ZoneKind::GpuBar {
                self.draw_paint_rect(rt, br, RectF::new(cx - 160.0, cy - 18.0, 320.0, 36.0), col, &z.id, 0, &z.name);
            } else {
                self.draw_paint_circle(rt, br, cx, cy, 34.0, col, &z.id, 0, &z.name);
            }
        }

        if let Some(li) = self.hover_led && let Some(n) = self.led_nodes.get(li) {
            let col = frames.get(&n.zone_id).and_then(|v| v.get(n.led_index)).copied().unwrap_or(RgbColor::BLACK);
            self.draw_text(rt, br, &format!("{}  {}", n.tooltip, col.to_hex()), &self.fonts.small, RectF::new(vis.x + 16.0, vis.y + vis.h - 22.0, vis.w - 32.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_CENTER);
        }

        // Slim Master Mode Selector Bar + Independent GPU ≥ 80°C Alert Overlay Toggle
        let mbar = RectF::new(area.x, vis.y + vis.h + 16.0, area.w, 56.0);
        self.fill_card(rt, br, mbar, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
        self.draw_text(rt, br, "Master mode", &self.fonts.body_semi, RectF::new(mbar.x + 20.0, mbar.y, 110.0, mbar.h), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        let combo_w = (mbar.w - 430.0).clamp(240.0, 360.0);
        self.draw_combo(rt, br, RectF::new(mbar.x + 128.0, mbar.y + 10.0, combo_w, 36.0), master.label(), HitId::MasterModeCombo);
        self.draw_checkbox(rt, br, mbar.x + mbar.w - 256.0, mbar.y + 16.0, 238.0, "GPU ≥ 80°C alert flash", is_alert_zone, HitId::ZoneAlertCheck);

        // Contextual Controls ONLY for the selected Master Mode (everything else stays off & hidden)
        let cy0 = mbar.y + mbar.h + 16.0;
        let gap = 16.0;
        let cw = (area.w - gap) * 0.5;

        match master {
            ZoneMasterMode::Off => {
                let card = RectF::new(area.x, cy0, area.w, 120.0);
                self.fill_card(rt, br, card, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Zone is turned off", &self.fonts.h2, RectF::new(card.x + 24.0, card.y + 30.0, card.w - 48.0, 26.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_CENTER);
                self.draw_text(rt, br, "Choose a mode from Master mode above to configure lighting, music, progress bar or telemetry.", &self.fonts.body, RectF::new(card.x + 24.0, card.y + 62.0, card.w - 48.0, 24.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_CENTER);
            }
            ZoneMasterMode::Solid => {
                let left = RectF::new(area.x, cy0, cw, 168.0);
                self.fill_card(rt, br, left, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Solid color", &self.fonts.small_semi, RectF::new(left.x + 18.0, left.y + 18.0, left.w - 36.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                let rr = RectF::new(left.x + 18.0, left.y + 42.0, left.w - 36.0, 38.0);
                self.fill_card(rt, br, rr, 8.0, c4(RECESSED_BG), rgba(255, 255, 255, if self.hover_id == Some(HitId::PrimaryColorBtn) { 0.24 } else { 0.11 }));
                self.fill_card(rt, br, RectF::new(rr.x + 12.0, rr.y + 9.0, 20.0, 20.0), 4.0, rgb(cfg.primary_color), rgba(255, 255, 255, 0.40));
                self.draw_text(rt, br, &cfg.primary_color.to_hex(), &self.fonts.body_semi, RectF::new(rr.x + 42.0, rr.y, rr.w - 50.0, 38.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.hit_boxes.push(HitBox { rect: rr, id: HitId::PrimaryColorBtn });
                let step = (left.w - 36.0) / 8.0;
                for (i, &sc) in QUICK_SWATCHES.iter().enumerate() {
                    let sr = RectF::new(left.x + 18.0 + i as f32 * step + 2.0, left.y + 102.0, step - 4.0, 28.0);
                    self.fill_card(rt, br, sr, 6.0, rgb(sc), rgba(255, 255, 255, 0.32));
                    self.hit_boxes.push(HitBox { rect: sr, id: HitId::Swatch(i) });
                }

                let right = RectF::new(area.x + cw + gap, cy0, cw, 168.0);
                self.fill_card(rt, br, right, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Brightness", &self.fonts.small_semi, RectF::new(right.x + 18.0, right.y + 20.0, 140.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, &format!("{}%", cfg.brightness), &self.fonts.body_semi, RectF::new(right.x + right.w - 72.0, right.y + 18.0, 54.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.draw_slider(rt, br, RectF::new(right.x + 18.0, right.y + 46.0, right.w - 36.0, 24.0), cfg.brightness, 0, 100, SliderKind::Brightness);
                if can_flash_save {
                    self.draw_glass_button(rt, br, RectF::new(right.x + 18.0, right.y + 98.0, 196.0, 34.0), "Save to flash memory", 0, HitId::SaveFlashBtn);
                    if let Some((msg, ok)) = &self.flash_status {
                        self.draw_text(rt, br, msg, &self.fonts.small, RectF::new(right.x + 18.0, right.y + 138.0, right.w - 36.0, 18.0), if *ok { rgba(110, 231, 183, 1.0) } else { rgba(253, 164, 175, 1.0) }, DWRITE_TEXT_ALIGNMENT_LEADING);
                    }
                }
            }
            ZoneMasterMode::Custom => {
                let left = RectF::new(area.x, cy0, cw, 196.0);
                self.fill_card(rt, br, left, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Brush & gradient colors", &self.fonts.small_semi, RectF::new(left.x + 18.0, left.y + 16.0, left.w - 36.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                let bw = (left.w - 46.0) * 0.5;
                for (px, col, id) in [(left.x + 18.0, cfg.primary_color, HitId::PrimaryColorBtn), (left.x + 28.0 + bw, cfg.secondary_color, HitId::SecondaryColorBtn)] {
                    let rr = RectF::new(px, left.y + 40.0, bw, 36.0);
                    self.fill_card(rt, br, rr, 8.0, c4(RECESSED_BG), rgba(255, 255, 255, if self.hover_id == Some(id) { 0.24 } else { 0.11 }));
                    self.fill_card(rt, br, RectF::new(px + 10.0, rr.y + 9.0, 18.0, 18.0), 4.0, rgb(col), rgba(255, 255, 255, 0.40));
                    self.draw_text(rt, br, &col.to_hex(), &self.fonts.body_semi, RectF::new(px + 36.0, rr.y, bw - 42.0, 36.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
                    self.hit_boxes.push(HitBox { rect: rr, id });
                }
                let step = (left.w - 36.0) / 8.0;
                for (i, &sc) in QUICK_SWATCHES.iter().enumerate() {
                    let sr = RectF::new(left.x + 18.0 + i as f32 * step + 2.0, left.y + 92.0, step - 4.0, 26.0);
                    self.fill_card(rt, br, sr, 6.0, rgb(sc), rgba(255, 255, 255, 0.32));
                    self.hit_boxes.push(HitBox { rect: sr, id: HitId::Swatch(i) });
                }
                self.draw_glass_button(rt, br, RectF::new(left.x + 18.0, left.y + 136.0, bw, 34.0), if self.paint_mode { "Paint brush: On" } else { "Paint brush: Off" }, if self.paint_mode { 1 } else { 0 }, HitId::PaintModeBtn);
                self.draw_glass_button(rt, br, RectF::new(left.x + 28.0 + bw, left.y + 136.0, bw, 34.0), "Apply gradient", 0, HitId::GradientBtn);

                let right = RectF::new(area.x + cw + gap, cy0, cw, 196.0);
                self.fill_card(rt, br, right, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Brightness", &self.fonts.small_semi, RectF::new(right.x + 18.0, right.y + 20.0, 140.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, &format!("{}%", cfg.brightness), &self.fonts.body_semi, RectF::new(right.x + right.w - 72.0, right.y + 18.0, 54.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.draw_slider(rt, br, RectF::new(right.x + 18.0, right.y + 46.0, right.w - 36.0, 24.0), cfg.brightness, 0, 100, SliderKind::Brightness);
                self.draw_text(rt, br, "Click or drag across the LEDs above to paint individual pixels.", &self.fonts.small, RectF::new(right.x + 18.0, right.y + 98.0, right.w - 36.0, 22.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_LEADING);
            }
            ZoneMasterMode::RainbowWave | ZoneMasterMode::Fire => {
                let card = RectF::new(area.x, cy0, area.w, 196.0);
                self.fill_card(rt, br, card, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Brightness", &self.fonts.small_semi, RectF::new(card.x + 20.0, card.y + 22.0, 140.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, &format!("{}%", cfg.brightness), &self.fonts.body_semi, RectF::new(card.x + card.w - 76.0, card.y + 20.0, 54.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.draw_slider(rt, br, RectF::new(card.x + 20.0, card.y + 48.0, card.w - 40.0, 24.0), cfg.brightness, 0, 100, SliderKind::Brightness);

                self.draw_text(rt, br, "Animation speed", &self.fonts.small_semi, RectF::new(card.x + 20.0, card.y + 88.0, 160.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, &format!("{}%", cfg.speed), &self.fonts.body_semi, RectF::new(card.x + card.w - 76.0, card.y + 86.0, 54.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.draw_slider(rt, br, RectF::new(card.x + 20.0, card.y + 114.0, card.w - 40.0, 24.0), cfg.speed, 1, 100, SliderKind::Speed);

                self.draw_checkbox(rt, br, card.x + 20.0, card.y + 154.0, card.w - 40.0, "Reverse effect direction", cfg.reverse, HitId::ReverseCheck);
            }
            ZoneMasterMode::Breathing => {
                let left = RectF::new(area.x, cy0, cw, 196.0);
                self.fill_card(rt, br, left, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Color", &self.fonts.small_semi, RectF::new(left.x + 18.0, left.y + 18.0, left.w - 36.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                let rr = RectF::new(left.x + 18.0, left.y + 42.0, left.w - 36.0, 38.0);
                self.fill_card(rt, br, rr, 8.0, c4(RECESSED_BG), rgba(255, 255, 255, if self.hover_id == Some(HitId::PrimaryColorBtn) { 0.24 } else { 0.11 }));
                self.fill_card(rt, br, RectF::new(rr.x + 12.0, rr.y + 9.0, 20.0, 20.0), 4.0, rgb(cfg.primary_color), rgba(255, 255, 255, 0.40));
                self.draw_text(rt, br, &cfg.primary_color.to_hex(), &self.fonts.body_semi, RectF::new(rr.x + 42.0, rr.y, rr.w - 50.0, 38.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.hit_boxes.push(HitBox { rect: rr, id: HitId::PrimaryColorBtn });
                let step = (left.w - 36.0) / 8.0;
                for (i, &sc) in QUICK_SWATCHES.iter().enumerate() {
                    let sr = RectF::new(left.x + 18.0 + i as f32 * step + 2.0, left.y + 102.0, step - 4.0, 28.0);
                    self.fill_card(rt, br, sr, 6.0, rgb(sc), rgba(255, 255, 255, 0.32));
                    self.hit_boxes.push(HitBox { rect: sr, id: HitId::Swatch(i) });
                }

                let right = RectF::new(area.x + cw + gap, cy0, cw, 196.0);
                self.fill_card(rt, br, right, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Brightness", &self.fonts.small_semi, RectF::new(right.x + 18.0, right.y + 20.0, 140.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, &format!("{}%", cfg.brightness), &self.fonts.body_semi, RectF::new(right.x + right.w - 72.0, right.y + 18.0, 54.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.draw_slider(rt, br, RectF::new(right.x + 18.0, right.y + 46.0, right.w - 36.0, 24.0), cfg.brightness, 0, 100, SliderKind::Brightness);

                self.draw_text(rt, br, "Animation speed", &self.fonts.small_semi, RectF::new(right.x + 18.0, right.y + 88.0, 160.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, &format!("{}%", cfg.speed), &self.fonts.body_semi, RectF::new(right.x + right.w - 72.0, right.y + 86.0, 54.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.draw_slider(rt, br, RectF::new(right.x + 18.0, right.y + 114.0, right.w - 36.0, 24.0), cfg.speed, 1, 100, SliderKind::Speed);

                self.draw_checkbox(rt, br, right.x + 18.0, right.y + 154.0, right.w - 36.0, "Reverse effect direction", cfg.reverse, HitId::ReverseCheck);
            }
            ZoneMasterMode::TwoToneFlow | ZoneMasterMode::Comet | ZoneMasterMode::CyberPulse => {
                let left = RectF::new(area.x, cy0, cw, 196.0);
                self.fill_card(rt, br, left, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Colors", &self.fonts.small_semi, RectF::new(left.x + 18.0, left.y + 18.0, left.w - 36.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                let bw = (left.w - 46.0) * 0.5;
                for (px, col, id) in [(left.x + 18.0, cfg.primary_color, HitId::PrimaryColorBtn), (left.x + 28.0 + bw, cfg.secondary_color, HitId::SecondaryColorBtn)] {
                    let rr = RectF::new(px, left.y + 42.0, bw, 38.0);
                    self.fill_card(rt, br, rr, 8.0, c4(RECESSED_BG), rgba(255, 255, 255, if self.hover_id == Some(id) { 0.24 } else { 0.11 }));
                    self.fill_card(rt, br, RectF::new(px + 10.0, rr.y + 10.0, 18.0, 18.0), 4.0, rgb(col), rgba(255, 255, 255, 0.40));
                    self.draw_text(rt, br, &col.to_hex(), &self.fonts.body_semi, RectF::new(px + 36.0, rr.y, bw - 42.0, 38.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
                    self.hit_boxes.push(HitBox { rect: rr, id });
                }
                let step = (left.w - 36.0) / 8.0;
                for (i, &sc) in QUICK_SWATCHES.iter().enumerate() {
                    let sr = RectF::new(left.x + 18.0 + i as f32 * step + 2.0, left.y + 102.0, step - 4.0, 28.0);
                    self.fill_card(rt, br, sr, 6.0, rgb(sc), rgba(255, 255, 255, 0.32));
                    self.hit_boxes.push(HitBox { rect: sr, id: HitId::Swatch(i) });
                }

                let right = RectF::new(area.x + cw + gap, cy0, cw, 196.0);
                self.fill_card(rt, br, right, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Brightness", &self.fonts.small_semi, RectF::new(right.x + 18.0, right.y + 20.0, 140.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, &format!("{}%", cfg.brightness), &self.fonts.body_semi, RectF::new(right.x + right.w - 72.0, right.y + 18.0, 54.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.draw_slider(rt, br, RectF::new(right.x + 18.0, right.y + 46.0, right.w - 36.0, 24.0), cfg.brightness, 0, 100, SliderKind::Brightness);

                self.draw_text(rt, br, "Animation speed", &self.fonts.small_semi, RectF::new(right.x + 18.0, right.y + 88.0, 160.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, &format!("{}%", cfg.speed), &self.fonts.body_semi, RectF::new(right.x + right.w - 72.0, right.y + 86.0, 54.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.draw_slider(rt, br, RectF::new(right.x + 18.0, right.y + 114.0, right.w - 36.0, 24.0), cfg.speed, 1, 100, SliderKind::Speed);

                self.draw_checkbox(rt, br, right.x + 18.0, right.y + 154.0, right.w - 36.0, "Reverse effect direction", cfg.reverse, HitId::ReverseCheck);
            }
            ZoneMasterMode::MusicSpectrum | ZoneMasterMode::MusicBassPulse | ZoneMasterMode::MusicMeter => {
                let left = RectF::new(area.x, cy0, cw, 174.0);
                self.fill_card(rt, br, left, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Audio colors", &self.fonts.small_semi, RectF::new(left.x + 18.0, left.y + 18.0, left.w - 36.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                let bw = (left.w - 46.0) * 0.5;
                for (px, col, id) in [(left.x + 18.0, cfg.primary_color, HitId::PrimaryColorBtn), (left.x + 28.0 + bw, cfg.secondary_color, HitId::SecondaryColorBtn)] {
                    let rr = RectF::new(px, left.y + 42.0, bw, 38.0);
                    self.fill_card(rt, br, rr, 8.0, c4(RECESSED_BG), rgba(255, 255, 255, if self.hover_id == Some(id) { 0.24 } else { 0.11 }));
                    self.fill_card(rt, br, RectF::new(px + 10.0, rr.y + 10.0, 18.0, 18.0), 4.0, rgb(col), rgba(255, 255, 255, 0.40));
                    self.draw_text(rt, br, &col.to_hex(), &self.fonts.body_semi, RectF::new(px + 36.0, rr.y, bw - 42.0, 38.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
                    self.hit_boxes.push(HitBox { rect: rr, id });
                }
                let step = (left.w - 36.0) / 8.0;
                for (i, &sc) in QUICK_SWATCHES.iter().enumerate() {
                    let sr = RectF::new(left.x + 18.0 + i as f32 * step + 2.0, left.y + 102.0, step - 4.0, 28.0);
                    self.fill_card(rt, br, sr, 6.0, rgb(sc), rgba(255, 255, 255, 0.32));
                    self.hit_boxes.push(HitBox { rect: sr, id: HitId::Swatch(i) });
                }

                let right = RectF::new(area.x + cw + gap, cy0, cw, 174.0);
                self.fill_card(rt, br, right, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Brightness", &self.fonts.small_semi, RectF::new(right.x + 18.0, right.y + 20.0, 140.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, &format!("{}%", cfg.brightness), &self.fonts.body_semi, RectF::new(right.x + right.w - 72.0, right.y + 18.0, 54.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.draw_slider(rt, br, RectF::new(right.x + 18.0, right.y + 46.0, right.w - 36.0, 24.0), cfg.brightness, 0, 100, SliderKind::Brightness);
                self.draw_checkbox(rt, br, right.x + 18.0, right.y + 102.0, right.w - 36.0, "Reverse effect direction", cfg.reverse, HitId::ReverseCheck);
            }
            ZoneMasterMode::ProgressBar => {
                let is_prog_pri = st.auto_case_progress_overlay && st.progress_zone_id.as_deref() == Some(sel_id.as_str());
                let is_prog_mir = st.mirror_progress_to_cooler_ring && st.progress_mirror_zone_id.as_deref() == Some(sel_id.as_str());
                let left = RectF::new(area.x, cy0, cw, 182.0);
                self.fill_card(rt, br, left, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_icon_badge(rt, br, left.x + 18.0, left.y + 16.0, 32.0, RgbColor::new(56, 189, 248), IconGlyph::Progress);
                self.draw_text(rt, br, "Progress bar", &self.fonts.card_title, RectF::new(left.x + 60.0, left.y + 14.0, left.w - 80.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, "Steam downloads, file copies, renders & CLI --progress.", &self.fonts.small, RectF::new(left.x + 60.0, left.y + 34.0, left.w - 80.0, 16.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                let hbw = (left.w - 48.0) * 0.5;
                self.draw_checkbox(rt, br, left.x + 18.0, left.y + 68.0, hbw, "Primary", is_prog_pri, HitId::ZoneProgPrimaryCheck);
                self.draw_checkbox(rt, br, left.x + 28.0 + hbw, left.y + 68.0, hbw, "Mirror", is_prog_mir, HitId::ZoneProgMirrorCheck);
                self.draw_checkbox(rt, br, left.x + 18.0, left.y + 98.0, left.w - 110.0, "Fill from bottom to top", st.progress_bottom_to_top, HitId::BottomUpCheck);
                if prog.source_app == "Preview Demo" || prog.source_app == "CLI / Script" {
                    self.draw_glass_button(rt, br, RectF::new(left.x + left.w - 86.0, left.y + 96.0, 68.0, 24.0), "Stop", 2, HitId::StopTestBtn);
                }
                let tbw = (left.w - 52.0) / 3.0;
                self.draw_glass_button(rt, br, RectF::new(left.x + 18.0, left.y + 134.0, tbw, 32.0), "Download", 1, HitId::TestDownloadBtn);
                self.draw_glass_button(rt, br, RectF::new(left.x + 26.0 + tbw, left.y + 134.0, tbw, 32.0), "File copy", 0, HitId::TestCopyBtn);
                self.draw_glass_button(rt, br, RectF::new(left.x + 34.0 + tbw * 2.0, left.y + 134.0, tbw, 32.0), "Render", 0, HitId::TestRenderBtn);

                let right = RectF::new(area.x + cw + gap, cy0, cw, 182.0);
                self.fill_card(rt, br, right, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Brightness", &self.fonts.small_semi, RectF::new(right.x + 18.0, right.y + 20.0, 140.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, &format!("{}%", cfg.brightness), &self.fonts.body_semi, RectF::new(right.x + right.w - 72.0, right.y + 18.0, 54.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.draw_slider(rt, br, RectF::new(right.x + 18.0, right.y + 46.0, right.w - 36.0, 24.0), cfg.brightness, 0, 100, SliderKind::Brightness);
                self.draw_text(rt, br, "All other lighting effects stay paused while Progress Bar is active.", &self.fonts.small, RectF::new(right.x + 18.0, right.y + 102.0, right.w - 36.0, 22.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_LEADING);
            }
            ZoneMasterMode::TelemetryGauge => {
                let left = RectF::new(area.x, cy0, cw, 174.0);
                self.fill_card(rt, br, left, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                let t_sub = if tel.has_gpu {
                    format!("Live: GPU {}°C ({}%)  •  CPU {}%", tel.gpu_temp_c, tel.gpu_load_pct, tel.cpu_load_pct)
                } else {
                    format!("Live: GPU N/A  •  CPU {}%", tel.cpu_load_pct)
                };
                self.draw_icon_badge(rt, br, left.x + 18.0, left.y + 16.0, 32.0, RgbColor::new(245, 166, 35), IconGlyph::Gauge);
                self.draw_text(rt, br, "Telemetry gauge", &self.fonts.card_title, RectF::new(left.x + 60.0, left.y + 14.0, left.w - 80.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, &t_sub, &self.fonts.small, RectF::new(left.x + 60.0, left.y + 34.0, left.w - 80.0, 16.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, "Idle gauge metric", &self.fonts.small_semi, RectF::new(left.x + 18.0, left.y + 62.0, left.w - 36.0, 16.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_combo(rt, br, RectF::new(left.x + 18.0, left.y + 82.0, left.w - 36.0, 36.0), st.idle_telemetry_mode.label(), HitId::IdleTelemetryCombo);
                self.draw_checkbox(rt, br, left.x + 18.0, left.y + 130.0, left.w - 36.0, "Fill from bottom to top", st.progress_bottom_to_top, HitId::BottomUpCheck);

                let right = RectF::new(area.x + cw + gap, cy0, cw, 174.0);
                self.fill_card(rt, br, right, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                self.draw_text(rt, br, "Brightness", &self.fonts.small_semi, RectF::new(right.x + 18.0, right.y + 20.0, 140.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                self.draw_text(rt, br, &format!("{}%", cfg.brightness), &self.fonts.body_semi, RectF::new(right.x + right.w - 72.0, right.y + 18.0, 54.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.draw_slider(rt, br, RectF::new(right.x + 18.0, right.y + 46.0, right.w - 36.0, 24.0), cfg.brightness, 0, 100, SliderKind::Brightness);
                self.draw_text(rt, br, "All other lighting effects stay paused while Telemetry Gauge is active.", &self.fonts.small, RectF::new(right.x + 18.0, right.y + 102.0, right.w - 36.0, 22.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_LEADING);
            }
        }
        self.scroll_y = 0.0;
    }

    fn draw_paint_circle(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, cx: f32, cy: f32, r: f32, col: RgbColor, zone_id: &str, idx: usize, zname: &str) {
        let lit = (col.r as u32 + col.g as u32 + col.b as u32) > 12;
        if lit { self.draw_radial_glow(rt, cx, cy, (r * 2.3).clamp(16.0, 62.0), (r * 2.3).clamp(16.0, 62.0), col, 0.44); }
        let ni = self.led_nodes.len();
        let hov = self.hover_led == Some(ni);
        unsafe {
            let e = D2D1_ELLIPSE { point: D2D_POINT_2F { X: cx, Y: cy }, radiusX: r, radiusY: r };
            br.SetColor(&if lit { rgb(col) } else { rgba(255, 255, 255, 0.08) });
            rt.FillEllipse(&e, br);
            br.SetColor(&if hov { rgba(255, 255, 255, 0.95) } else { rgba(255, 255, 255, 0.28) });
            rt.DrawEllipse(&e, br, if hov { 2.0 } else { 1.0 }, None);
        }
        self.led_nodes.push(LedNode { zone_id: zone_id.into(), led_index: idx, tooltip: format!("{zname} • LED {}", idx + 1) });
        self.hit_boxes.push(HitBox { rect: RectF::new(cx - r - 3.0, cy - r - 3.0, r * 2.0 + 6.0, r * 2.0 + 6.0), id: HitId::LedDot(ni) });
    }

    fn draw_paint_rect(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, rect: RectF, col: RgbColor, zone_id: &str, idx: usize, zname: &str) {
        let lit = (col.r as u32 + col.g as u32 + col.b as u32) > 12;
        if lit {
            let gr = (rect.w.max(rect.h) * 0.8).clamp(18.0, 68.0);
            self.draw_radial_glow(rt, rect.x + rect.w * 0.5, rect.y + rect.h * 0.5, gr, gr * 0.7, col, 0.40);
        }
        let ni = self.led_nodes.len();
        let hov = self.hover_led == Some(ni);
        self.fill_card(rt, br, rect, 6.0, if lit { rgb(col) } else { rgba(255, 255, 255, 0.08) }, if hov { rgba(255, 255, 255, 0.95) } else { rgba(255, 255, 255, 0.24) });
        self.led_nodes.push(LedNode { zone_id: zone_id.into(), led_index: idx, tooltip: format!("{zname} • LED {}", idx + 1) });
        self.hit_boxes.push(HitBox { rect: RectF::new(rect.x - 2.0, rect.y - 2.0, rect.w + 4.0, rect.h + 4.0), id: HitId::LedDot(ni) });
    }

    // --- Page: Settings (clipped scroll + config backup/recovery) ---
    fn render_settings_page(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, area: RectF, st: &StateFileModel) {
        let y0 = self.draw_page_header(rt, br, area, "Settings", "Tray behavior, Windows startup, CLI pipe control and portable config.", false);
        let clip_r = RectF::new(area.x - 4.0, y0 - 2.0, area.w + 8.0, area.y + area.h - y0 + 16.0);
        unsafe { rt.PushAxisAlignedClip(&clip_r.r(), windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
        let sy = y0 - self.scroll_y;

        self.draw_setting_row_card(rt, br, RectF::new(area.x, sy, area.w, 68.0), RgbColor::new(69, 191, 200), IconGlyph::Gear, "Minimize to system tray on close", "Keep lighting and progress bar running silently in the background.", st.minimize_to_tray_on_close, HitId::TrayCloseToggle);
        let startup_on = is_auto_start_enabled();
        let startup_desc = match &self.startup_status {
            Some((msg, _)) => msg.clone(),
            None if startup_on => "Enabled - launches silently into the tray when you sign in.".into(),
            None => "Launches silently into the tray when you sign in.".into(),
        };
        self.draw_setting_row_card(rt, br, RectF::new(area.x, sy + 80.0, area.w, 68.0), RgbColor::new(46, 140, 247), IconGlyph::Power, "Start minimized with Windows", &startup_desc, startup_on, HitId::StartupToggle);
        self.draw_setting_row_card(rt, br, RectF::new(area.x, sy + 160.0, area.w, 68.0), RgbColor::new(124, 106, 246), IconGlyph::Progress, "CLI pipe listener", "Accept --progress and --preset commands from scripts.", st.pipe_server_enabled, HitId::PipeServerToggle);
        let bridge_count = self.engine.controllers().iter().filter(|c| c.driver_family.contains("OpenRGB")).count();
        let bridge_desc = if !st.openrgb_bridge_enabled {
            format!("Off - zero network activity. Enable to bridge OpenRGB Server ({}).", st.openrgb_host)
        } else if bridge_count > 0 {
            format!("Connected at {} - {} bridged controller(s) ready.", st.openrgb_host, bridge_count)
        } else {
            format!("Enabled ({}) - start OpenRGB SDK Server, then click Rescan.", st.openrgb_host)
        };
        self.draw_setting_row_card(rt, br, RectF::new(area.x, sy + 240.0, area.w, 68.0), RgbColor::new(56, 189, 248), IconGlyph::Usb, "OpenRGB SDK bridge (optional)", &bridge_desc, st.openrgb_bridge_enabled, HitId::OpenRgbToggle);

        let af = RectF::new(area.x, sy + 320.0, area.w, 148.0);
        self.fill_card(rt, br, af, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
        let cur = self.engine.active_focus_label();
        let f_desc = if cur.is_empty() { "Switch profiles automatically for fullscreen video or games.".into() } else { format!("Active: {cur}") };
        self.draw_icon_badge(rt, br, af.x + 18.0, af.y + 12.0, 34.0, RgbColor::new(124, 106, 246), IconGlyph::Focus);
        self.draw_text(rt, br, "App-focus profiles", &self.fonts.card_title, RectF::new(af.x + 64.0, af.y + 10.0, af.w - 140.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, &f_desc, &self.fonts.small, RectF::new(af.x + 64.0, af.y + 29.0, af.w - 140.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_toggle(rt, br, af.x + af.w - 60.0, af.y + 18.0, st.auto_focus_profiles, HitId::AutoFocusToggle);
        let hw = (af.w - 54.0) * 0.5;
        self.draw_text(rt, br, "Fullscreen video / media", &self.fonts.small_semi, RectF::new(af.x + 18.0, af.y + 68.0, hw, 16.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_combo(rt, br, RectF::new(af.x + 18.0, af.y + 90.0, hw, 36.0), &st.media_fullscreen_preset, HitId::MediaFocusCombo);
        self.draw_text(rt, br, "Games & creative apps", &self.fonts.small_semi, RectF::new(af.x + 36.0 + hw, af.y + 68.0, hw, 16.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_combo(rt, br, RectF::new(af.x + 36.0 + hw, af.y + 90.0, hw, 36.0), &st.gaming_preset, HitId::GameFocusCombo);

        let (upd_checking, upd_downloading, upd_avail, upd_status) = self
            .update_state
            .lock()
            .map(|u| (u.checking, u.downloading, u.available.clone(), u.status.clone()))
            .unwrap_or((false, false, None, None));
        let upd_card = RectF::new(area.x, sy + 480.0, area.w, 72.0);
        self.fill_card(rt, br, upd_card, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
        let upd_desc = if upd_downloading {
            "Downloading update and preparing restart…".into()
        } else if upd_checking {
            "Checking GitHub Releases for updates…".into()
        } else if let Some(info) = &upd_avail {
            format!("Update available: v{} (current v{}).", info.version, env!("CARGO_PKG_VERSION"))
        } else if let Some((msg, _)) = &upd_status {
            msg.clone()
        } else if st.auto_update_check {
            format!("v{} - checks GitHub Releases automatically on launch.", env!("CARGO_PKG_VERSION"))
        } else {
            format!("v{} - automatic update checks are off.", env!("CARGO_PKG_VERSION"))
        };
        self.draw_icon_badge(rt, br, upd_card.x + 18.0, upd_card.y + 19.0, 34.0, RgbColor::new(74, 222, 128), IconGlyph::Spark);
        self.draw_text(rt, br, "Automatic updates", &self.fonts.card_title, RectF::new(upd_card.x + 64.0, upd_card.y + 16.0, upd_card.w - 380.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, &upd_desc, &self.fonts.small, RectF::new(upd_card.x + 64.0, upd_card.y + 36.0, upd_card.w - 490.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_glass_button(rt, br, RectF::new(upd_card.x + upd_card.w - 418.0, upd_card.y + 20.0, 98.0, 32.0), "What's new", 0, HitId::ShowChangelogBtn);
        if upd_avail.is_some() && !upd_downloading {
            self.draw_glass_button(rt, br, RectF::new(upd_card.x + upd_card.w - 310.0, upd_card.y + 20.0, 138.0, 32.0), "Update & restart", 1, HitId::ApplyUpdateBtn);
        } else {
            self.draw_glass_button(rt, br, RectF::new(upd_card.x + upd_card.w - 310.0, upd_card.y + 20.0, 138.0, 32.0), if upd_checking { "Checking…" } else { "Check now" }, 0, HitId::CheckUpdateBtn);
        }
        self.draw_toggle(rt, br, upd_card.x + upd_card.w - 60.0, upd_card.y + 25.0, st.auto_update_check, HitId::AutoUpdateToggle);

        let cfg = RectF::new(area.x, sy + 564.0, area.w, 72.0);
        self.fill_card(rt, br, cfg, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
        let cst = self.engine.config_load_status().label();
        let bak = if self.engine.backup_exists() { "available" } else { "none yet" };
        self.draw_icon_badge(rt, br, cfg.x + 18.0, cfg.y + 19.0, 34.0, RgbColor::new(52, 195, 118), IconGlyph::Board);
        self.draw_text(rt, br, "Configuration & recovery", &self.fonts.card_title, RectF::new(cfg.x + 64.0, cfg.y + 16.0, cfg.w - 316.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, &format!("Schema v{}  •  Status: {cst}  •  Backup: {bak}", crate::engine::CURRENT_SCHEMA_VERSION), &self.fonts.small, RectF::new(cfg.x + 64.0, cfg.y + 36.0, cfg.w - 316.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        if self.engine.backup_exists() {
            self.draw_glass_button(rt, br, RectF::new(cfg.x + cfg.w - 246.0, cfg.y + 20.0, 128.0, 32.0), "Restore backup", 0, HitId::RestoreBackupBtn);
        }
        self.draw_glass_button(rt, br, RectF::new(cfg.x + cfg.w - 110.0, cfg.y + 20.0, 92.0, 32.0), "Reset", 2, HitId::ResetConfigBtn);

        let code = RectF::new(area.x, sy + 652.0, area.w, 108.0);
        self.fill_card(rt, br, code, 12.0, c4(RECESSED_BG), c4(GLASS_BORDER));
        self.draw_text(rt, br, "SpiderRGB.exe --progress 65 --label \"FFmpeg\"\nSpiderRGB.exe --progress-done\nSpiderRGB.exe --preset \"Music Party\"\nSpiderRGB.exe --probe", &self.fonts.mono, RectF::new(code.x + 18.0, code.y + 14.0, code.w - 36.0, code.h - 24.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, "Portable config saves atomically to spiderrgb_state.json beside SpiderRGB.exe after your first change.", &self.fonts.small, RectF::new(area.x + 4.0, code.y + code.h + 12.0, area.w - 8.0, 20.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_LEADING);

        let total_h = (code.y + code.h + 44.0 + self.scroll_y) - y0;
        let max_scroll = (total_h - (area.y + area.h - y0)).max(0.0);
        if self.scroll_y > max_scroll { self.scroll_y = max_scroll; }
        unsafe { rt.PopAxisAlignedClip(); }
    }

    // --- Page 5: Help & Diagnostics ---
    fn render_diagnostics_page(
        &mut self,
        rt: &ID2D1RenderTarget,
        br: &ID2D1SolidColorBrush,
        area: RectF,
        ctrls: &[crate::engine::ControllerInfo],
        zones: &[ZoneInfo],
    ) {
        let y0 = self.draw_page_header(rt, br, area, "Help & diagnostics", "Passive scan summary, compatibility status, recent events and local report export.", true);
        let clip_r = RectF::new(area.x - 4.0, y0 - 2.0, area.w + 8.0, area.y + area.h - y0 + 16.0);
        unsafe { rt.PushAxisAlignedClip(&clip_r.r(), windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
        let mut cy = y0 - self.scroll_y;

        let sum = RectF::new(area.x, cy, area.w, if self.diag_status.is_some() { 104.0 } else { 80.0 });
        self.fill_card(rt, br, sum, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
        let sys = self.engine.sys_info();
        self.draw_icon_badge(rt, br, sum.x + 18.0, sum.y + 22.0, 36.0, RgbColor::new(245, 190, 72), IconGlyph::Gauge);
        self.draw_text(rt, br, &format!("{} controller(s)  •  {} active zone(s)  •  Config: {}", ctrls.len(), zones.len(), self.engine.config_load_status().label()), &self.fonts.card_title, RectF::new(sum.x + 68.0, sum.y + 18.0, sum.w - 260.0, 22.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, &format!("v{}  •  {}  •  {}  •  Report excludes personal usernames/paths", env!("CARGO_PKG_VERSION"), sys.motherboard_name, sys.gpu_name), &self.fonts.small, RectF::new(sum.x + 68.0, sum.y + 42.0, sum.w - 260.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_glass_button(rt, br, RectF::new(sum.x + sum.w - 172.0, sum.y + 23.0, 154.0, 34.0), "Export report", 1, HitId::ExportDiagBtn);
        if let Some((msg, ok)) = &self.diag_status {
            self.draw_text(rt, br, msg, &self.fonts.small, RectF::new(sum.x + 68.0, sum.y + 72.0, sum.w - 88.0, 18.0), if *ok { rgba(110, 231, 183, 1.0) } else { rgba(253, 164, 175, 1.0) }, DWRITE_TEXT_ALIGNMENT_LEADING);
        }
        cy += sum.h + 16.0;

        self.draw_text(rt, br, "DETECTED HARDWARE & COMPATIBILITY", &self.fonts.section, RectF::new(area.x + 2.0, cy, 320.0, 20.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_LEADING);
        cy += 24.0;
        let cands = self.engine.hardware_candidates();
        if cands.is_empty() {
            let e = RectF::new(area.x, cy, area.w, 58.0);
            self.fill_card(rt, br, e, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
            self.draw_text(rt, br, "No RGB vendor HID or GPU I2C candidates found during last passive scan.", &self.fonts.small, e, c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_CENTER);
            cy += 72.0;
        } else {
            for cand in cands.iter().take(12) {
                let rr = RectF::new(area.x, cy, area.w, 54.0);
                self.fill_card(rt, br, rr, 10.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                let title = format!("{}  {}  -  {}", cand.kind, cand.identifier, cand.matched_driver.as_deref().unwrap_or("No matching driver"));
                self.draw_text(rt, br, &title, &self.fonts.body_semi, RectF::new(rr.x + 16.0, rr.y + 8.0, rr.w - 170.0, 18.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
                let note = if cand.note.is_empty() { format!("Zones: {}  •  Status: {}", cand.zones, cand.init_status) } else { format!("Status: {}  •  {}", cand.init_status, cand.note) };
                self.draw_text(rt, br, &note, &self.fonts.small, RectF::new(rr.x + 16.0, rr.y + 28.0, rr.w - 170.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
                let pr = RectF::new(rr.x + rr.w - 122.0, rr.y + 16.0, 106.0, 22.0);
                let (bg, fg) = match cand.compatibility {
                    crate::diagnostics::CompatibilityStatus::Verified | crate::diagnostics::CompatibilityStatus::Tested => (rgba(52, 211, 153, 0.22), rgba(167, 243, 208, 1.0)),
                    crate::diagnostics::CompatibilityStatus::Experimental => (rgba(245, 190, 72, 0.24), rgba(254, 243, 199, 1.0)),
                    _ => (rgba(255, 255, 255, 0.08), rgba(203, 213, 225, 0.85)),
                };
                self.fill_rr(rt, br, pr, 11.0, bg);
                self.draw_text(rt, br, cand.compatibility.label(), &self.fonts.small_semi, pr, fg, DWRITE_TEXT_ALIGNMENT_CENTER);
                cy += 62.0;
            }
            cy += 8.0;
        }

        self.draw_text(rt, br, "SUPPORTED ADAPTERS & COMPATIBILITY MATRIX", &self.fonts.section, RectF::new(area.x + 2.0, cy, 380.0, 20.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_LEADING);
        cy += 24.0;
        let compat_db = crate::diagnostics::load_compatibility_db();
        for entry in compat_db.iter().take(12) {
            let rr = RectF::new(area.x, cy, area.w, 54.0);
            self.fill_card(rt, br, rr, 10.0, c4(GLASS_CARD), c4(GLASS_BORDER));
            self.draw_text(rt, br, &entry.display_name, &self.fonts.body_semi, RectF::new(rr.x + 16.0, rr.y + 8.0, rr.w - 170.0, 18.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
            let sub = format!("{}  •  {}", entry.match_rule, entry.supported_features.join(", "));
            self.draw_text(rt, br, &sub, &self.fonts.small, RectF::new(rr.x + 16.0, rr.y + 28.0, rr.w - 170.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
            let pr = RectF::new(rr.x + rr.w - 122.0, rr.y + 16.0, 106.0, 22.0);
            let st_low = entry.status.to_ascii_lowercase();
            let (bg, fg, lbl) = match st_low.as_str() {
                "verified" => (rgba(52, 211, 153, 0.24), rgba(167, 243, 208, 1.0), "Verified"),
                "tested" => (rgba(52, 211, 153, 0.22), rgba(167, 243, 208, 1.0), "Tested"),
                "experimental" => (rgba(245, 190, 72, 0.24), rgba(254, 243, 199, 1.0), "Experimental"),
                _ => (rgba(255, 255, 255, 0.08), rgba(203, 213, 225, 0.85), "Detected only"),
            };
            self.fill_rr(rt, br, pr, 11.0, bg);
            self.draw_text(rt, br, lbl, &self.fonts.small_semi, pr, fg, DWRITE_TEXT_ALIGNMENT_CENTER);
            cy += 62.0;
        }
        cy += 8.0;

        self.draw_text(rt, br, "RECENT EVENTS", &self.fonts.section, RectF::new(area.x + 2.0, cy, 220.0, 20.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_LEADING);
        cy += 24.0;
        let logs = crate::diagnostics::recent_logs(6);
        let lh = (logs.len().max(1) as f32 * 20.0 + 22.0).max(54.0);
        let lbox = RectF::new(area.x, cy, area.w, lh);
        self.fill_card(rt, br, lbox, 12.0, c4(RECESSED_BG), c4(GLASS_BORDER));
        if logs.is_empty() {
            self.draw_text(rt, br, "No events logged yet.", &self.fonts.mono, lbox, c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_CENTER);
        } else {
            let mut lines = String::new();
            for e in &logs {
                let cat = e.category.map(|c| format!(" [{}]", c.code())).unwrap_or_default();
                lines.push_str(&format!("[{}] {}/{}{}: {}\n", e.level.as_str(), e.module, e.event, cat, e.message));
            }
            self.draw_text(rt, br, lines.trim_end(), &self.fonts.mono, RectF::new(lbox.x + 14.0, lbox.y + 10.0, lbox.w - 28.0, lbox.h - 20.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        }
        cy += lh + 16.0;

        let guide = RectF::new(area.x, cy, area.w, 108.0);
        self.fill_card(rt, br, guide, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
        self.draw_text(rt, br, "Quick troubleshooting", &self.fonts.card_title, RectF::new(guide.x + 18.0, guide.y + 12.0, guide.w - 36.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, "• 0 zones: Confirm your device matches a supported family above, or click Export report and share spiderrgb_diag.txt.\n• Busy / access denied: Close conflicting vendor RGB software (e.g., MSI Center, G HUB) and click Rescan.\n• Config issues: Use Settings → Restore backup or Reset. CLI passive dump: SpiderRGB.exe --diag", &self.fonts.small, RectF::new(guide.x + 18.0, guide.y + 36.0, guide.w - 36.0, 62.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        cy += 120.0;

        let total_h = (cy + self.scroll_y) - y0;
        let max_scroll = (total_h - (area.y + area.h - y0)).max(0.0);
        if self.scroll_y > max_scroll { self.scroll_y = max_scroll; }
        unsafe { rt.PopAxisAlignedClip(); }
    }

    // --- Header Setup & LED Counter Wizard Modal (matched frosted glass!) ---
    fn render_discovery_overlay(
        &mut self,
        rt: &ID2D1RenderTarget,
        br: &ID2D1SolidColorBrush,
        st: &StateFileModel,
        ctrls: &[crate::engine::ControllerInfo],
        zones: &[ZoneInfo],
    ) {
        let Some(scroll) = self.discovery.as_mut().map(|d| {
            d.controller_ids = ctrls.iter().map(|c| c.id.clone()).collect();
            let max_s = ctrls.len().saturating_sub(4);
            if d.scroll > max_s { d.scroll = max_s; }
            d.scroll
        }) else { return };

        let full = RectF::new(0.0, 0.0, self.client_w, self.client_h);
        self.fill_rr(rt, br, full, 0.0, rgba(0, 0, 0, 0.68));
        self.hit_boxes.push(HitBox { rect: full, id: HitId::DiscBackdrop });

        let mw = 740.0;
        let mh = 540.0;
        let mx = (self.client_w - mw) * 0.5;
        let my = ((self.client_h - mh) * 0.5).max(16.0);
        self.fill_card(rt, br, RectF::new(mx, my, mw, mh), 16.0, c4(PANEL_DARK), rgba(255, 255, 255, 0.14));

        self.draw_text(rt, br, "Device discovery", &self.fonts.h2, RectF::new(mx + 24.0, my + 18.0, 420.0, 28.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        let sub = format!("Found {} controller(s)  •  {} active zone(s)  •  Configure components below", ctrls.len(), zones.len());
        self.draw_text(rt, br, &sub, &self.fonts.small, RectF::new(mx + 24.0, my + 46.0, mw - 180.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_glass_button(rt, br, RectF::new(mx + mw - 134.0, my + 20.0, 110.0, 32.0), "Rescan", 0, HitId::DiscRescanBtn);

        unsafe {
            br.SetColor(&rgba(255, 255, 255, 0.07));
            rt.DrawLine(D2D_POINT_2F { X: mx + 24.0, Y: my + 76.0 }, D2D_POINT_2F { X: mx + mw - 24.0, Y: my + 76.0 }, br, 1.0, None);
        }

        let mut cy = my + 90.0;
        if ctrls.is_empty() {
            let empty = RectF::new(mx + 24.0, cy + 12.0, mw - 48.0, 210.0);
            self.fill_card(rt, br, empty, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
            self.draw_text(rt, br, "No compatible native RGB devices found", &self.fonts.card_title, RectF::new(empty.x + 24.0, empty.y + 42.0, empty.w - 48.0, 24.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_CENTER);
            let cands = self.engine.hardware_candidates().len();
            let msg = format!("Scanned {} hardware candidate(s) passively.\nEnable the optional OpenRGB SDK bridge or export a report to add support.", cands);
            self.draw_text(rt, br, &msg, &self.fonts.body, RectF::new(empty.x + 36.0, empty.y + 72.0, empty.w - 72.0, 44.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_CENTER);
            let bw = 186.0;
            let bx = empty.x + (empty.w - (bw * 2.0 + 12.0)) * 0.5;
            self.draw_glass_button(rt, br, RectF::new(bx, empty.y + 138.0, bw, 34.0), if st.openrgb_bridge_enabled { "OpenRGB bridge: On" } else { "Enable OpenRGB bridge" }, 1, HitId::EnableOpenRgbQuickBtn);
            self.draw_glass_button(rt, br, RectF::new(bx + bw + 12.0, empty.y + 138.0, bw, 34.0), "Export report", 0, HitId::ExportDiagBtn);
        } else {
            let vis_end = (scroll + 4).min(ctrls.len());
            for i in scroll..vis_end {
                let c = &ctrls[i];
                let cr = RectF::new(mx + 24.0, cy, mw - 48.0, 68.0);
                self.fill_card(rt, br, cr, 12.0, c4(GLASS_CARD), c4(GLASS_BORDER));
                let badge_col = if !c.enabled { RgbColor::new(92, 104, 124) } else if c.needs_setup { RgbColor::new(245, 190, 72) } else { RgbColor::new(52, 195, 118) };
                self.draw_icon_badge(rt, br, cr.x + 16.0, cr.y + 17.0, 34.0, badge_col, IconGlyph::Usb);
                self.draw_text(rt, br, &c.name, &self.fonts.body_semi, RectF::new(cr.x + 62.0, cr.y + 12.0, cr.w - 280.0, 20.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
                let setup_txt = if c.needs_setup { "Needs header setup" } else if c.enabled { "Enabled" } else { "Off" };
                let meta = format!("{}  •  {}  •  {} zone(s)  •  {}", c.driver_family, c.compatibility.label(), c.zone_count, setup_txt);
                self.draw_text(rt, br, &meta, &self.fonts.small, RectF::new(cr.x + 62.0, cr.y + 36.0, cr.w - 280.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);

                let has_passive = self.engine.zones(true).iter().any(|z| z.controller_id == c.id && z.is_passive_header);
                if has_passive {
                    self.draw_glass_button(rt, br, RectF::new(cr.x + cr.w - 168.0, cr.y + 19.0, 96.0, 30.0), "Configure", if c.needs_setup { 1 } else { 0 }, HitId::DiscConfigureCtrl(i));
                }
                self.draw_toggle(rt, br, cr.x + cr.w - 58.0, cr.y + 23.0, c.enabled, HitId::DiscCtrlToggle(i));
                cy += 78.0;
            }
            if ctrls.len() > 4 {
                self.draw_text(rt, br, &format!("Scroll to view more ({} total controllers)", ctrls.len()), &self.fonts.small, RectF::new(mx + 24.0, cy - 4.0, mw - 48.0, 18.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_CENTER);
            }

            // Quick-pick universal light strip progress bar zone
            let pr = RectF::new(mx + 24.0, my + mh - 122.0, mw - 48.0, 56.0);
            self.fill_card(rt, br, pr, 12.0, c4(RECESSED_BG), c4(GLASS_BORDER));
            self.draw_icon_badge(rt, br, pr.x + 14.0, pr.y + 12.0, 32.0, RgbColor::new(56, 189, 248), IconGlyph::Progress);
            self.draw_text(rt, br, "Progress bar light strip (optional)", &self.fonts.body_semi, RectF::new(pr.x + 56.0, pr.y + 10.0, 290.0, 18.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
            self.draw_text(rt, br, "Downloads, file copies, renders & CLI --progress", &self.fonts.small, RectF::new(pr.x + 56.0, pr.y + 29.0, 320.0, 16.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
            let zlbl = st.progress_zone_id.as_deref()
                .and_then(|id| zones.iter().find(|z| z.id == id))
                .map(|z| z.name.clone())
                .unwrap_or_else(|| "None (Disabled)".into());
            self.draw_combo(rt, br, RectF::new(pr.x + pr.w - 280.0, pr.y + 11.0, 264.0, 34.0), &zlbl, HitId::DiscProgressCombo);
        }

        self.draw_glass_button(rt, br, RectF::new(mx + 24.0, my + mh - 48.0, 134.0, 32.0), "Export report", 0, HitId::ExportDiagBtn);
        self.draw_glass_button(rt, br, RectF::new(mx + mw - 234.0, my + mh - 48.0, 92.0, 32.0), "Close", 0, HitId::DiscCloseBtn);
        self.draw_glass_button(rt, br, RectF::new(mx + mw - 134.0, my + mh - 48.0, 110.0, 32.0), "Done", 1, HitId::DiscDoneBtn);
    }

    fn render_wizard_overlay(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush) {
        let Some((hdr_ids, active_idx, zone_id, max_leds, only_single, custom_name, search, model_label, per_unit, qty, chained, led_count, scroll)) = self.wizard.as_ref().map(|w| {
            (w.header_ids.clone(), w.active_header_idx, w.zone_id.clone(), w.max_leds, w.only_single_led, w.custom_name.clone(), w.search.clone(), w.model_label.clone(), w.per_unit_leds, w.quantity, w.daisy_chained, w.led_count, w.list_scroll)
        }) else { return };

        let full = RectF::new(0.0, 0.0, self.client_w, self.client_h);
        self.fill_rr(rt, br, full, 0.0, rgba(0, 0, 0, 0.68));
        self.hit_boxes.push(HitBox { rect: full, id: HitId::WizBackdrop });

        let mw = 680.0;
        let mh = 516.0;
        let mx = (self.client_w - mw) * 0.5;
        let my = ((self.client_h - mh) * 0.5).max(16.0);
        self.fill_card(rt, br, RectF::new(mx, my, mw, mh), 16.0, c4(PANEL_DARK), rgba(255, 255, 255, 0.14));
        self.draw_text(rt, br, "Header setup & LED counter", &self.fonts.h2, RectF::new(mx + 22.0, my + 16.0, 320.0, 26.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_glass_button(rt, br, RectF::new(mx + mw - 146.0, my + 14.0, 124.0, 30.0), "Blink to identify", 1, HitId::WizIdentifyBtn);

        let mut tx = mx + 22.0;
        for (i, hid) in hdr_ids.iter().enumerate() {
            let lbl = self.engine.zone_info(hid).map(|z| z.short_label).unwrap_or_else(|| hid.clone());
            let tw = (lbl.len() as f32 * 6.5 + 24.0).clamp(80.0, 140.0);
            self.draw_glass_button(rt, br, RectF::new(tx, my + 52.0, tw, 28.0), &lbl, if i == active_idx { 1 } else { 0 }, HitId::WizHeaderTab(i));
            tx += tw + 8.0;
            if tx > mx + mw - 100.0 { break; }
        }

        self.draw_text(rt, br, "Display name", &self.fonts.small_semi, RectF::new(mx + 22.0, my + 90.0, 200.0, 16.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        let name_box = RectF::new(mx + 22.0, my + 108.0, mw - 44.0, 34.0);
        let nf = self.focused_field == Some(TextFieldKind::WizardName);
        self.fill_card(rt, br, name_box, 8.0, c4(RECESSED_BG), if nf { rgba(96, 165, 250, 0.68) } else { rgba(255, 255, 255, 0.11) });
        self.draw_text(rt, br, &format!("{}{}", custom_name, if nf { "|" } else { "" }), &self.fonts.body, RectF::new(name_box.x + 12.0, name_box.y, name_box.w - 24.0, name_box.h), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.hit_boxes.push(HitBox { rect: name_box, id: HitId::WizNameBox });

        let lw = 336.0;
        self.draw_text(rt, br, "Connected fan / strip model", &self.fonts.small_semi, RectF::new(mx + 22.0, my + 152.0, lw, 16.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        let sbox = RectF::new(mx + 22.0, my + 170.0, lw, 32.0);
        let sf = self.focused_field == Some(TextFieldKind::WizardSearch);
        self.fill_card(rt, br, sbox, 8.0, c4(RECESSED_BG), if sf { rgba(96, 165, 250, 0.68) } else { rgba(255, 255, 255, 0.11) });
        let (stxt, sfg) = if search.is_empty() && !sf { ("Search brand or model...".into(), c4(TEXT_MUTED)) } else { (format!("{search}{}", if sf { "|" } else { "" }), c4(TEXT_PRIMARY)) };
        self.draw_text(rt, br, &stxt, &self.fonts.body, RectF::new(sbox.x + 10.0, sbox.y, sbox.w - 20.0, sbox.h), sfg, DWRITE_TEXT_ALIGNMENT_LEADING);
        self.hit_boxes.push(HitBox { rect: sbox, id: HitId::WizSearchBox });

        let matches: Vec<(String, String)> = self.engine.db.search(&search, only_single).into_iter().map(|e| (e.id.clone(), e.display_name())).collect();
        let list_r = RectF::new(mx + 22.0, my + 210.0, lw, 240.0);
        self.fill_card(rt, br, list_r, 10.0, c4(RECESSED_BG), rgba(255, 255, 255, 0.10));
        let vis = 7usize;
        let sc = scroll.min(matches.len().saturating_sub(vis));
        let cur_mid = self.wizard.as_ref().and_then(|w| w.model_id.clone());
        for (row, idx) in (sc..(sc + vis).min(matches.len())).enumerate() {
            let (ref mid, ref label) = matches[idx];
            let rr = RectF::new(list_r.x + 6.0, list_r.y + 6.0 + row as f32 * 32.0, list_r.w - 12.0, 30.0);
            if cur_mid.as_deref() == Some(mid.as_str()) { self.fill_rr(rt, br, rr, 6.0, rgba(86, 142, 240, 0.36)); }
            else if self.hover_id == Some(HitId::WizModelRow(row)) { self.fill_rr(rt, br, rr, 6.0, rgba(255, 255, 255, 0.10)); }
            self.draw_text(rt, br, label, &self.fonts.small, RectF::new(rr.x + 10.0, rr.y, rr.w - 16.0, rr.h), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
            self.hit_boxes.push(HitBox { rect: rr, id: HitId::WizModelRow(row) });
        }
        if let Some(w) = self.wizard.as_mut() {
            w.list_scroll = sc;
            w.filtered_model_ids = matches.into_iter().skip(sc).take(vis).map(|(id, _)| id).collect();
        }

        let rx = mx + 374.0;
        let rw = mw - 396.0;
        let card = RectF::new(rx, my + 152.0, rw, 298.0);
        self.fill_card(rt, br, card, 10.0, c4(GLASS_CARD), c4(GLASS_BORDER));
        self.draw_text(rt, br, model_label.as_deref().unwrap_or("Custom / manual"), &self.fonts.body_semi, RectF::new(rx + 16.0, card.y + 14.0, rw - 32.0, 20.0), rgba(186, 230, 253, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, &format!("{zone_id} (max {max_leds})"), &self.fonts.small, RectF::new(rx + 16.0, card.y + 34.0, rw - 32.0, 16.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_LEADING);

        self.draw_text(rt, br, "Quantity", &self.fonts.body, RectF::new(rx + 16.0, card.y + 66.0, 120.0, 26.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_glass_button(rt, br, RectF::new(rx + rw - 114.0, card.y + 64.0, 32.0, 28.0), "−", 0, HitId::WizQtyMinus);
        self.draw_text(rt, br, &qty.to_string(), &self.fonts.body_semi, RectF::new(rx + rw - 80.0, card.y + 64.0, 34.0, 28.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_CENTER);
        self.draw_glass_button(rt, br, RectF::new(rx + rw - 44.0, card.y + 64.0, 32.0, 28.0), "+", 0, HitId::WizQtyPlus);
        self.draw_checkbox(rt, br, rx + 16.0, card.y + 102.0, rw - 32.0, "Daisy-chained (multiply LEDs)", chained, HitId::WizChainToggle);
        let note = if per_unit > 0 && qty > 1 && chained { format!("{qty} × {per_unit} = {} LEDs", (qty * per_unit).min(max_leds)) } else if per_unit > 0 { format!("{per_unit} LEDs per unit") } else { "Adjust directly below".into() };
        self.draw_text(rt, br, &note, &self.fonts.small, RectF::new(rx + 16.0, card.y + 128.0, rw - 32.0, 16.0), c4(TEXT_MUTED), DWRITE_TEXT_ALIGNMENT_LEADING);

        let cal = RectF::new(rx + 16.0, card.y + 156.0, rw - 32.0, 126.0);
        self.fill_card(rt, br, cal, 10.0, c4(RECESSED_BG), rgba(96, 165, 250, 0.28));
        self.draw_text(rt, br, "Live LED counter", &self.fonts.body_semi, RectF::new(cal.x + 12.0, cal.y + 12.0, cal.w - 24.0, 18.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_text(rt, br, "Stop when the white tip hits the last LED.", &self.fonts.small, RectF::new(cal.x + 12.0, cal.y + 32.0, cal.w - 24.0, 18.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);
        self.draw_glass_button(rt, br, RectF::new(cal.x + 14.0, cal.y + 66.0, 46.0, 40.0), "−", 0, HitId::WizLedMinus);
        self.draw_text(rt, br, &format!("{led_count} LED{}", if led_count == 1 { "" } else { "s" }), &self.fonts.h2, RectF::new(cal.x + 64.0, cal.y + 66.0, cal.w - 128.0, 40.0), rgba(125, 211, 252, 1.0), DWRITE_TEXT_ALIGNMENT_CENTER);
        self.draw_glass_button(rt, br, RectF::new(cal.x + cal.w - 60.0, cal.y + 66.0, 46.0, 40.0), "+", 1, HitId::WizLedPlus);

        self.draw_glass_button(rt, br, RectF::new(mx + 22.0, my + mh - 48.0, 150.0, 32.0), "Mark unused", 2, HitId::WizMarkUnusedBtn);
        self.draw_glass_button(rt, br, RectF::new(mx + mw - 234.0, my + mh - 48.0, 92.0, 32.0), "Cancel", 0, HitId::WizCancelBtn);
        self.draw_glass_button(rt, br, RectF::new(mx + mw - 132.0, my + mh - 48.0, 110.0, 32.0), "Save & apply", 1, HitId::WizSaveBtn);
    }

    fn render_changelog_overlay(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush) {
        let Some((title, body)) = self.changelog_modal.clone() else { return };
        let full = RectF::new(0.0, 0.0, self.client_w, self.client_h);
        self.fill_rr(rt, br, full, 0.0, rgba(0, 0, 0, 0.68));
        self.hit_boxes.push(HitBox { rect: full, id: HitId::ChangelogBackdrop });

        let (mw, mh) = (560.0, 360.0);
        let mx = (self.client_w - mw) * 0.5;
        let my = (self.client_h - mh) * 0.5;
        self.fill_card(rt, br, RectF::new(mx, my, mw, mh), 16.0, c4(PANEL_DARK), rgba(74, 222, 128, 0.30));
        self.draw_icon_badge(rt, br, mx + 24.0, my + 20.0, 34.0, RgbColor::new(74, 222, 128), IconGlyph::Spark);
        self.draw_text(rt, br, &title, &self.fonts.h2, RectF::new(mx + 70.0, my + 22.0, mw - 100.0, 28.0), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);

        let body_box = RectF::new(mx + 24.0, my + 70.0, mw - 48.0, mh - 140.0);
        self.fill_card(rt, br, body_box, 10.0, c4(RECESSED_BG), c4(GLASS_BORDER));
        self.draw_text(rt, br, &body, &self.fonts.body, RectF::new(body_box.x + 16.0, body_box.y + 14.0, body_box.w - 32.0, body_box.h - 28.0), c4(TEXT_SUB), DWRITE_TEXT_ALIGNMENT_LEADING);

        self.draw_glass_button(rt, br, RectF::new(mx + mw - 134.0, my + mh - 52.0, 110.0, 34.0), "Got it", 1, HitId::ChangelogCloseBtn);
    }

    fn render_dropdown_overlay(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush) {
        let (kind, panel, vis, scroll, selected_idx, visible_items) = {
            let Some(dd) = self.dropdown.as_mut() else { return };
            let max_vis = 8usize;
            let vis = dd.items.len().min(max_vis);
            let ph = vis as f32 * 30.0 + 10.0;
            let py = if dd.anchor.y + dd.anchor.h + 4.0 + ph > self.client_h - 10.0 {
                (dd.anchor.y - ph - 4.0).max(16.0)
            } else {
                dd.anchor.y + dd.anchor.h + 4.0
            };
            let panel = RectF::new(dd.anchor.x, py, dd.anchor.w, ph);
            dd.panel_rect = panel;
            let end = (dd.scroll + vis).min(dd.items.len());
            (dd.kind, panel, vis, dd.scroll, dd.selected_idx, dd.items[dd.scroll..end].to_vec())
        };

        self.fill_card(rt, br, panel, 10.0, c4(PANEL_DARK), rgba(255, 255, 255, 0.14));
        for i in 0..vis {
            let idx = scroll + i;
            let Some((label, _)) = visible_items.get(i) else { break };
            let rr = RectF::new(panel.x + 5.0, panel.y + 5.0 + i as f32 * 30.0, panel.w - 10.0, 28.0);
            if idx == selected_idx { self.fill_rr(rt, br, rr, 6.0, rgba(86, 142, 240, 0.34)); }
            else if self.hover_id == Some(HitId::DropdownItem(idx)) { self.fill_rr(rt, br, rr, 6.0, rgba(255, 255, 255, 0.12)); }
            let tx = if kind == DropdownKind::PresetList {
                let sw = self.engine.preset_preview_color(label);
                self.fill_card(rt, br, RectF::new(rr.x + 8.0, rr.y + 8.0, 12.0, 12.0), 3.0, rgb(sw), rgba(255, 255, 255, 0.30));
                28.0
            } else {
                10.0
            };
            self.draw_text(rt, br, label, &self.fonts.body, RectF::new(rr.x + tx, rr.y, rr.w - tx - 8.0, rr.h), c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_LEADING);
            self.hit_boxes.push(HitBox { rect: rr, id: HitId::DropdownItem(idx) });
        }
    }

    fn render_tooltip_overlay(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush) {
        if self.dropdown.is_some() { return; }
        let Some((text, anchor)) = self.hover_tooltip else { return };
        let est_w = (text.chars().count() as f32 * 6.8 + 20.0).clamp(58.0, 220.0);
        let th = 26.0;
        let mut tx = anchor.x + (anchor.w - est_w) * 0.5;
        tx = tx.clamp(8.0, (self.client_w - est_w - 8.0).max(8.0));
        let ty = if anchor.y + anchor.h + 6.0 + th > self.client_h - 8.0 {
            (anchor.y - th - 6.0).max(8.0)
        } else {
            anchor.y + anchor.h + 6.0
        };
        let tr = RectF::new(tx, ty, est_w, th);
        self.fill_card(rt, br, tr, 6.0, rgba(16, 20, 28, 0.96), rgba(255, 255, 255, 0.22));
        self.draw_text(rt, br, text, &self.fonts.small_semi, tr, c4(TEXT_PRIMARY), DWRITE_TEXT_ALIGNMENT_CENTER);
    }

    // --- Hit-testing & Actions ---
    fn hit_test(&self, px: f32, py: f32) -> Option<HitId> {
        if let Some(dd) = &self.dropdown {
            for hb in self.hit_boxes.iter().rev() {
                if matches!(hb.id, HitId::DropdownItem(_)) && hb.rect.contains(px, py) { return Some(hb.id); }
            }
            if dd.panel_rect.contains(px, py) { return None; }
        }
        if self.changelog_modal.is_some() {
            for hb in self.hit_boxes.iter().rev() {
                if matches!(hb.id, HitId::ChangelogCloseBtn | HitId::CapMin | HitId::CapMax | HitId::CapClose)
                    && hb.rect.contains(px, py)
                {
                    return Some(hb.id);
                }
            }
            return Some(HitId::ChangelogBackdrop);
        }
        if self.new_profile_modal.is_some() {
            for hb in self.hit_boxes.iter().rev() {
                if matches!(hb.id, HitId::NewProfNameBox | HitId::NewProfCreateBtn | HitId::NewProfCancelBtn | HitId::CapMin | HitId::CapMax | HitId::CapClose)
                    && hb.rect.contains(px, py)
                {
                    return Some(hb.id);
                }
            }
            return Some(HitId::NewProfBackdrop);
        }
        if self.wizard.is_some() {
            for hb in self.hit_boxes.iter().rev() {
                let is_wiz = matches!(
                    hb.id,
                    HitId::WizHeaderTab(_) | HitId::WizNameBox | HitId::WizSearchBox | HitId::WizModelRow(_)
                    | HitId::WizQtyMinus | HitId::WizQtyPlus | HitId::WizChainToggle | HitId::WizLedMinus | HitId::WizLedPlus
                    | HitId::WizIdentifyBtn | HitId::WizMarkUnusedBtn | HitId::WizCancelBtn | HitId::WizSaveBtn
                    | HitId::CapMin | HitId::CapMax | HitId::CapClose
                );
                if is_wiz && hb.rect.contains(px, py) { return Some(hb.id); }
            }
            return Some(HitId::WizBackdrop);
        }
        if self.discovery.is_some() {
            for hb in self.hit_boxes.iter().rev() {
                let is_disc = matches!(
                    hb.id,
                    HitId::DiscRescanBtn | HitId::DiscCtrlToggle(_) | HitId::DiscConfigureCtrl(_)
                    | HitId::DiscProgressCombo | HitId::DiscCloseBtn | HitId::DiscDoneBtn
                    | HitId::EnableOpenRgbQuickBtn | HitId::ExportDiagBtn
                    | HitId::CapMin | HitId::CapMax | HitId::CapClose
                );
                if is_disc && hb.rect.contains(px, py) { return Some(hb.id); }
            }
            return Some(HitId::DiscBackdrop);
        }
        for hb in self.hit_boxes.iter().rev() {
            if matches!(hb.id, HitId::DropdownItem(_)) { continue; }
            if hb.rect.contains(px, py) { return Some(hb.id); }
        }
        None
    }

    fn open_wizard(&mut self, target_zone_id: Option<&str>) {
        let all_passive: Vec<String> = self.engine.zones(true).into_iter().filter(|z| z.is_passive_header).map(|z| z.id).collect();
        if all_passive.is_empty() { return; }
        let idx = target_zone_id.and_then(|tid| all_passive.iter().position(|id| id == tid)).unwrap_or(0);
        self.load_wizard_header(all_passive, idx);
    }

    fn load_wizard_header(&mut self, header_ids: Vec<String>, idx: usize) {
        let zid = header_ids[idx].clone();
        let Some(zi) = self.engine.zone_info(&zid) else { return };
        let ov = self.engine.snapshot_state().zone_overrides.get(&zid).cloned().unwrap_or_default();
        let led_count = zi.led_count;
        self.wizard = Some(SetupWizard {
            header_ids,
            active_header_idx: idx,
            zone_id: zid.clone(),
            max_leds: zi.max_led_count,
            only_single_led: zi.max_led_count == 1,
            custom_name: zi.name,
            search: String::new(),
            model_id: ov.model_id,
            model_label: ov.model_label,
            kind: zi.kind,
            per_unit_leds: if ov.per_unit_leds > 0 { ov.per_unit_leds } else { led_count },
            quantity: if ov.quantity > 0 { ov.quantity } else { 1 },
            daisy_chained: ov.daisy_chained,
            led_count,
            list_scroll: 0,
            filtered_model_ids: Vec::new(),
        });
        self.engine.set_calibration(Some((zid, led_count)));
    }

    fn close_wizard(&mut self) {
        self.wizard = None;
        self.focused_field = None;
        self.engine.set_calibration(None);
    }

    fn sync_wizard_calibration(&self) {
        if let Some(w) = &self.wizard {
            self.engine.set_calibration(Some((w.zone_id.clone(), w.led_count)));
        }
    }

    fn open_dropdown(&mut self, kind: DropdownKind) {
        let anchor_id = match kind {
            DropdownKind::MasterMode => HitId::MasterModeCombo,
            DropdownKind::EffectMode => HitId::ModeCombo,
            DropdownKind::GlobalEffect => HitId::GlobalEffectCombo,
            DropdownKind::PresetList => HitId::PresetCombo,
            DropdownKind::IdleTelemetry => HitId::IdleTelemetryCombo,
            DropdownKind::MediaFocusPreset => HitId::MediaFocusCombo,
            DropdownKind::GameFocusPreset => HitId::GameFocusCombo,
            DropdownKind::ProgressZone if self.discovery.is_some() => HitId::DiscProgressCombo,
            DropdownKind::ProgressZone => HitId::ProgressZoneCombo,
            DropdownKind::MirrorZone => HitId::MirrorZoneCombo,
            DropdownKind::TelemetryZone => HitId::TelemetryZoneCombo,
            DropdownKind::AlertZone => HitId::AlertZoneCombo,
        };
        let Some(anchor) = self.hit_boxes.iter().find(|h| h.id == anchor_id).map(|h| h.rect) else { return };
        let st = self.engine.snapshot_state();
        let zones = self.engine.zones(false);
        let z_items = |cur: Option<&str>| {
            let mut v = vec![("None (Disabled)".to_string(), None)];
            for z in &zones { v.push((format!("{} ({} LED{})", z.name, z.led_count, if z.led_count == 1 { "" } else { "s" }), Some(z.id.clone()))); }
            let sel = cur.and_then(|cid| v.iter().position(|(_, id)| id.as_deref() == Some(cid))).unwrap_or(0);
            (v, sel)
        };
        let (items, sel) = match kind {
            DropdownKind::MasterMode => {
                let cur = self.selected_zone.as_deref()
                    .map(|id| {
                        let cm = st.components.get(id).map(|c| c.mode).unwrap_or(EffectType::Off);
                        ZoneMasterMode::from_state(&st, id, cm)
                    })
                    .unwrap_or(ZoneMasterMode::Off);
                (
                    ZoneMasterMode::ALL.iter().map(|m| (m.label().to_string(), None)).collect(),
                    ZoneMasterMode::ALL.iter().position(|m| *m == cur).unwrap_or(0),
                )
            }
            DropdownKind::EffectMode => {
                let cur = self.selected_zone.as_deref().and_then(|id| st.components.get(id)).map(|c| c.mode).unwrap_or(EffectType::Off);
                (EffectType::ALL.iter().map(|(_, l)| (l.to_string(), None)).collect(), EffectType::ALL.iter().position(|(m, _)| *m == cur).unwrap_or(0))
            }
            DropdownKind::GlobalEffect => {
                (EffectType::ALL.iter().map(|(_, l)| (l.to_string(), None)).collect(), EffectType::ALL.iter().position(|(m, _)| *m == self.global_effect).unwrap_or(0))
            }
            DropdownKind::PresetList => {
                let items: Vec<_> = self.engine.get_preset_names().into_iter().map(|n| (n, None)).collect();
                let idx = items.iter().position(|(p, _)| p == &self.selected_preset).unwrap_or(0);
                (items, idx)
            }
            DropdownKind::IdleTelemetry => (IdleTelemetryMode::ALL.iter().map(|m| (m.label().to_string(), None)).collect(), IdleTelemetryMode::ALL.iter().position(|m| *m == st.idle_telemetry_mode).unwrap_or(0)),
            DropdownKind::MediaFocusPreset => {
                let items: Vec<_> = self.engine.get_preset_names().into_iter().map(|n| (n, None)).collect();
                let idx = items.iter().position(|(p, _)| p == &st.media_fullscreen_preset).unwrap_or(0);
                (items, idx)
            }
            DropdownKind::GameFocusPreset => {
                let items: Vec<_> = self.engine.get_preset_names().into_iter().map(|n| (n, None)).collect();
                let idx = items.iter().position(|(p, _)| p == &st.gaming_preset).unwrap_or(0);
                (items, idx)
            }
            DropdownKind::ProgressZone => z_items(st.progress_zone_id.as_deref()),
            DropdownKind::MirrorZone => z_items(st.progress_mirror_zone_id.as_deref()),
            DropdownKind::TelemetryZone => z_items(st.telemetry_zone_id.as_deref()),
            DropdownKind::AlertZone => z_items(st.thermal_alert_zone_id.as_deref()),
        };
        let scroll = sel.saturating_sub(4).min(items.len().saturating_sub(8));
        self.dropdown = Some(OpenDropdown { kind, anchor, items, selected_idx: sel, scroll, panel_rect: RectF::new(0.0, 0.0, 0.0, 0.0) });
    }

    fn apply_slider_drag(&mut self, kind: SliderKind, rect: RectF, px: f32, persist: bool) {
        let Some(zone) = self.selected_zone.clone() else { return };
        let t = ((px - rect.x) / rect.w.max(1.0)).clamp(0.0, 1.0);
        match kind {
            SliderKind::Brightness => { let v = (t * 100.0).round() as i32; self.engine.update_component(&zone, persist, |c| c.brightness = v); }
            SliderKind::Speed => { let v = (1.0 + t * 99.0).round() as i32; self.engine.update_component(&zone, persist, |c| c.speed = v); }
        }
    }

    fn pick_color(&mut self, initial: RgbColor) -> Option<RgbColor> {
        let mut cc = CHOOSECOLORW { lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32, hwndOwner: self.hwnd, rgbResult: COLORREF(initial.to_colorref()), lpCustColors: self.custom_colors.as_mut_ptr(), Flags: CC_FULLOPEN | CC_RGBINIT, ..Default::default() };
        unsafe { ChooseColorW(&mut cc) }.as_bool().then(|| RgbColor::from_colorref(cc.rgbResult.0))
    }

    fn handle_click(&mut self, id: HitId, px: f32) {
        let was_dd = self.dropdown.is_some();
        if !matches!(id, HitId::DropdownItem(_)) { self.dropdown = None; }
        self.focused_field = match id {
            HitId::PresetNameBox => Some(TextFieldKind::PresetName),
            HitId::NewProfNameBox => Some(TextFieldKind::NewProfileName),
            HitId::WizNameBox => Some(TextFieldKind::WizardName),
            HitId::WizSearchBox => Some(TextFieldKind::WizardSearch),
            _ => None,
        };

        match id {
            HitId::CapMin => unsafe { let _ = ShowWindow(self.hwnd, SW_MINIMIZE); },
            HitId::CapMax => unsafe { let _ = ShowWindow(self.hwnd, if IsZoomed(self.hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE }); },
            HitId::CapClose => { if self.engine.snapshot_state().minimize_to_tray_on_close { self.hide_to_tray(); } else { self.exit_cleanly(); } }
            HitId::Nav(pg) => {
                if pg == Page::Devices {
                    self.in_profile = false;
                    self.editing_zone = false;
                    self.page = Page::Devices;
                } else if self.page == pg {
                    self.page = Page::Devices;
                } else {
                    self.page = pg;
                }
                self.scroll_y = 0.0;
            }
            HitId::BackFromSubpage => {
                self.page = Page::Devices;
                self.scroll_y = 0.0;
            }
            HitId::BackToProfiles => { self.in_profile = false; self.editing_zone = false; self.scroll_y = 0.0; }
            HitId::NewProfileBtn => {
                self.renaming_profile = None;
                self.new_profile_modal = Some(String::new());
                self.focused_field = Some(TextFieldKind::NewProfileName);
            }
            HitId::RenameActiveProfileBtn => {
                if let Some(cur) = self.engine.snapshot_state().active_profile_name {
                    self.renaming_profile = Some(cur.clone());
                    self.new_profile_modal = Some(cur);
                    self.focused_field = Some(TextFieldKind::NewProfileName);
                }
            }
            HitId::NewProfCancelBtn | HitId::NewProfBackdrop => {
                self.new_profile_modal = None;
                self.renaming_profile = None;
                self.focused_field = None;
            }
            HitId::NewProfCreateBtn => {
                let raw = self.new_profile_modal.take().unwrap_or_default();
                if let Some(old) = self.renaming_profile.take() {
                    let trimmed = raw.trim().to_string();
                    if self.engine.rename_custom_preset(&old, &trimmed) {
                        self.engine.set_notice(format!("Renamed profile to \"{trimmed}\"."), true);
                    } else {
                        self.engine.set_notice("Name is empty, built-in, or already used.", false);
                    }
                } else {
                    let created = self.engine.create_profile(&raw);
                    self.in_profile = true;
                    self.editing_zone = false;
                    self.scroll_y = 0.0;
                    self.engine.set_notice(format!("Created profile \"{created}\"."), true);
                }
                self.focused_field = None;
            }
            HitId::ProfileCard(i) => {
                if let Some(name) = self.profile_list_names.get(i).cloned() {
                    self.engine.load_profile_for_edit(&name);
                    self.in_profile = true;
                    self.editing_zone = false;
                    self.scroll_y = 0.0;
                }
            }
            HitId::ProfileToggle(i) => {
                if let Some(name) = self.profile_list_names.get(i).cloned() {
                    self.engine.toggle_profile_active(&name);
                }
            }
            HitId::ProfileDupBtn(i) => {
                if let Some(name) = self.profile_list_names.get(i).cloned() {
                    let _ = self.engine.duplicate_profile(&name);
                }
            }
            HitId::ProfileDelBtn(i) => {
                if let Some(name) = self.profile_list_names.get(i).cloned() {
                    let _ = self.engine.delete_profile(&name);
                }
            }
            HitId::HeaderRescan => self.engine.scan_hardware(),
            HitId::HeaderAllOff => self.engine.set_all_off(),
            HitId::BackToDevices => self.editing_zone = false,
            HitId::TileWizard | HitId::ConfigureHeadersBtn => self.open_wizard(None),
            HitId::SetupSelectedZoneBtn => { let z = self.selected_zone.clone(); self.open_wizard(z.as_deref()); }
            HitId::LightingMasterToggle => {
                let st = self.engine.snapshot_state();
                if !st.lighting_enabled {
                    self.engine.ensure_lighting_ready(false);
                    if self.engine.all_zones_off() && !st.auto_case_progress_overlay && !st.telemetry_enabled {
                        let preset = if self.selected_preset.eq_ignore_ascii_case("All Off") {
                            "Spider Red & Cyan".to_string()
                        } else {
                            self.selected_preset.clone()
                        };
                        self.engine.apply_preset(&preset);
                    }
                } else {
                    self.engine.update_state(|s| s.lighting_enabled = false);
                }
            }
            HitId::ZoneCard(i) => {
                if let Some(zid) = self.zone_list_ids.get(i).cloned() {
                    self.selected_zone = Some(zid);
                    self.editing_zone = true;
                    self.scroll_y = 0.0;
                }
            }
            HitId::ZonePowerToggle => {
                if let Some(zone) = self.selected_zone.clone() {
                    let st = self.engine.snapshot_state();
                    let cur_eff = self.engine.get_config(&zone).mode;
                    let cur_master = ZoneMasterMode::from_state(&st, &zone, cur_eff);
                    if cur_master == ZoneMasterMode::Off {
                        self.engine.ensure_lighting_ready(false);
                        let restore = self.last_active_mode.get(&zone).copied().filter(|&m| m != EffectType::Off).unwrap_or(EffectType::Solid);
                        self.engine.update_component(&zone, true, |c| c.mode = restore);
                    } else {
                        if cur_eff != EffectType::Off {
                            self.last_active_mode.insert(zone.clone(), cur_eff);
                        }
                        self.engine.update_state(|s| {
                            if s.progress_zone_id.as_deref() == Some(zone.as_str()) {
                                s.progress_zone_id = None;
                                s.auto_case_progress_overlay = false;
                            }
                            if s.progress_mirror_zone_id.as_deref() == Some(zone.as_str()) {
                                s.progress_mirror_zone_id = None;
                                s.mirror_progress_to_cooler_ring = false;
                            }
                            if s.telemetry_zone_id.as_deref() == Some(zone.as_str()) {
                                s.telemetry_zone_id = None;
                                if !s.gpu_thermal_alert_on_ring { s.telemetry_enabled = false; }
                            }
                        });
                        self.engine.update_component(&zone, true, |c| c.mode = EffectType::Off);
                    }
                }
            }
            HitId::CopyToAllBtn => { if let Some(z) = self.selected_zone.clone() { self.engine.ensure_lighting_ready(false); self.engine.apply_style_to_all(&z); } }
            HitId::ZoneResetBtn => { if let Some(z) = self.selected_zone.clone() { self.engine.reset_zone(&z); } }
            HitId::UndoBtn => { let _ = self.engine.undo_last_edit(); }
            HitId::MasterModeCombo => { if !was_dd { self.open_dropdown(DropdownKind::MasterMode); } }
            HitId::ModeCombo => { if !was_dd { self.open_dropdown(DropdownKind::EffectMode); } }
            HitId::PrimaryColorBtn => {
                if let Some(z) = self.selected_zone.clone() && let Some(c) = self.pick_color(self.engine.get_config(&z).primary_color) {
                    self.engine.ensure_lighting_ready(false);
                    self.engine.update_component(&z, true, |cfg| { cfg.primary_color = c; if cfg.mode == EffectType::Off { cfg.mode = EffectType::Solid; } });
                }
            }
            HitId::SecondaryColorBtn => {
                if let Some(z) = self.selected_zone.clone() && let Some(c) = self.pick_color(self.engine.get_config(&z).secondary_color) {
                    self.engine.ensure_lighting_ready(false);
                    self.engine.update_component(&z, true, |cfg| { cfg.secondary_color = c; if cfg.mode == EffectType::Off { cfg.mode = EffectType::TwoToneFlow; } });
                }
            }
            HitId::Swatch(i) => {
                if let Some(z) = self.selected_zone.clone() && let Some(&c) = QUICK_SWATCHES.get(i) {
                    self.engine.ensure_lighting_ready(false);
                    self.engine.update_component(&z, true, |cfg| { cfg.primary_color = c; if cfg.mode == EffectType::Off { cfg.mode = EffectType::Solid; } });
                }
            }
            HitId::PaintModeBtn => self.paint_mode = !self.paint_mode,
            HitId::GradientBtn => {
                if let Some(z) = self.selected_zone.clone() {
                    self.engine.ensure_lighting_ready(false);
                    let cfg = self.engine.get_config(&z);
                    self.engine.paint_gradient(&z, cfg.primary_color, cfg.secondary_color);
                }
            }
            HitId::Slider(kind) => {
                if let Some(r) = self.hit_boxes.iter().find(|h| h.id == HitId::Slider(kind)).map(|h| h.rect) {
                    self.dragging_slider = Some((kind, r));
                    unsafe { SetCapture(self.hwnd); }
                    self.apply_slider_drag(kind, r, px, false);
                }
            }
            HitId::ReverseCheck => { if let Some(z) = self.selected_zone.clone() { self.engine.update_component(&z, true, |c| c.reverse = !c.reverse); } }
            HitId::LedDot(idx) => {
                if let Some(n) = self.led_nodes.get(idx).cloned() && self.paint_mode {
                    self.engine.ensure_lighting_ready(false);
                    let p = self.engine.get_config(&n.zone_id).primary_color;
                    self.engine.paint_led(&n.zone_id, n.led_index, p);
                    self.is_dragging_paint = true;
                    unsafe { SetCapture(self.hwnd); }
                }
            }
            HitId::PresetCombo => { if !was_dd { self.open_dropdown(DropdownKind::PresetList); } }
            HitId::LoadPresetBtn => { let n = self.selected_preset.clone(); self.engine.apply_preset(&n); }
            HitId::GlobalEffectCombo => { if !was_dd { self.open_dropdown(DropdownKind::GlobalEffect); } }
            HitId::ApplyGlobalEffectBtn => self.engine.apply_effect_to_all(self.global_effect),
            HitId::SavePresetBtn => {
                let n = self.preset_name_input.trim().to_string();
                if n.is_empty() {
                    self.profile_status = Some(("Enter a profile name first.".into(), false));
                } else {
                    let existed = self.engine.get_preset_names().iter().any(|p| p == &n);
                    self.engine.save_custom_preset(&n);
                    self.selected_preset = n.clone();
                    self.preset_name_input.clear();
                    self.focused_field = None;
                    self.profile_status = Some((if existed { format!("Overwrote \"{n}\".") } else { format!("Saved \"{n}\".") }, true));
                }
            }
            HitId::DupPresetBtn => {
                let src = self.selected_preset.clone();
                let mut target = self.preset_name_input.trim().to_string();
                if target.is_empty() { target = format!("{src} Copy"); }
                if self.engine.duplicate_preset(&src, &target) {
                    self.selected_preset = target.clone();
                    self.preset_name_input.clear();
                    self.profile_status = Some((format!("Duplicated to \"{target}\"."), true));
                } else {
                    self.profile_status = Some(("Enter a unique non-built-in name.".into(), false));
                }
            }
            HitId::RenamePresetBtn => {
                let old = self.selected_preset.clone();
                let new_n = self.preset_name_input.trim().to_string();
                if self.engine.rename_custom_preset(&old, &new_n) {
                    self.selected_preset = new_n.clone();
                    self.preset_name_input.clear();
                    self.profile_status = Some((format!("Renamed to \"{new_n}\"."), true));
                } else {
                    self.profile_status = Some(("Enter a new unique name in the box first.".into(), false));
                }
            }
            HitId::DeletePresetBtn => {
                let old = self.selected_preset.clone();
                if self.engine.delete_custom_preset(&old) {
                    self.selected_preset = "Spider Red & Cyan".into();
                    self.profile_status = Some((format!("Deleted \"{old}\". Active lighting unchanged."), true));
                }
            }
            HitId::SaveFlashBtn => {
                if let Some(z) = self.selected_zone.clone() {
                    match self.engine.save_zone_to_flash(&z, self.engine.get_config(&z).primary_color) {
                        Ok(()) => self.flash_status = Some(("Saved to controller flash memory.".into(), true)),
                        Err((_, msg)) => self.flash_status = Some((msg, false)),
                    }
                }
            }
            HitId::MusicToggle => self.engine.update_state(|s| s.music_reactive_enabled = !s.music_reactive_enabled),
            HitId::QuickMusic(i) => {
                let modes = [EffectType::MusicSpectrum, EffectType::MusicBassPulse, EffectType::MusicMeter];
                if let Some(&m) = modes.get(i) {
                    self.global_effect = m;
                    self.engine.apply_effect_to_all(m);
                }
            }
            HitId::ProgToggle => self.engine.update_state(|s| s.auto_case_progress_overlay = !s.auto_case_progress_overlay),
            HitId::ProgressZoneCombo => { if !was_dd { self.open_dropdown(DropdownKind::ProgressZone); } }
            HitId::MirrorZoneCombo => { if !was_dd { self.open_dropdown(DropdownKind::MirrorZone); } }
            HitId::BottomUpCheck => self.engine.update_state(|s| s.progress_bottom_to_top = !s.progress_bottom_to_top),
            HitId::ZoneProgPrimaryCheck => {
                if let Some(z) = self.selected_zone.clone() {
                    self.engine.update_state(|s| {
                        let on = s.auto_case_progress_overlay && s.progress_zone_id.as_deref() == Some(z.as_str());
                        if on {
                            s.auto_case_progress_overlay = false;
                            s.progress_zone_id = None;
                        } else {
                            s.auto_case_progress_overlay = true;
                            s.progress_zone_id = Some(z);
                        }
                    });
                }
            }
            HitId::ZoneProgMirrorCheck => {
                if let Some(z) = self.selected_zone.clone() {
                    self.engine.update_state(|s| {
                        let on = s.mirror_progress_to_cooler_ring && s.progress_mirror_zone_id.as_deref() == Some(z.as_str());
                        if on {
                            s.mirror_progress_to_cooler_ring = false;
                            s.progress_mirror_zone_id = None;
                        } else {
                            s.mirror_progress_to_cooler_ring = true;
                            s.progress_mirror_zone_id = Some(z);
                        }
                    });
                }
            }
            HitId::ZoneAlertCheck => {
                if let Some(z) = self.selected_zone.clone() {
                    self.engine.update_state(|s| {
                        let on = s.gpu_thermal_alert_on_ring && s.thermal_alert_zone_id.as_deref() == Some(z.as_str());
                        if on {
                            s.gpu_thermal_alert_on_ring = false;
                            s.thermal_alert_zone_id = None;
                        } else {
                            s.telemetry_enabled = true;
                            s.gpu_thermal_alert_on_ring = true;
                            s.thermal_alert_zone_id = Some(z);
                        }
                    });
                }
            }
            HitId::TestDownloadBtn | HitId::TestCopyBtn | HitId::TestRenderBtn => {
                let cat = match id {
                    HitId::TestCopyBtn => ProgressCategory::FileTransfer,
                    HitId::TestRenderBtn => ProgressCategory::Render,
                    _ => ProgressCategory::Download,
                };
                if let Some(z) = self.selected_zone.clone() {
                    self.engine.update_state(|s| {
                        if s.progress_zone_id.is_none() {
                            s.progress_zone_id = Some(z);
                        }
                        s.auto_case_progress_overlay = true;
                    });
                }
                if self.engine.snapshot_state().progress_zone_id.is_some() {
                    self.engine.ensure_lighting_ready(false);
                    self.engine.trigger_progress_demo(cat);
                }
            }
            HitId::StopTestBtn => self.engine.stop_progress_demo(),
            HitId::TelemetryToggle => self.engine.update_state(|s| s.telemetry_enabled = !s.telemetry_enabled),
            HitId::IdleTelemetryCombo => { if !was_dd { self.open_dropdown(DropdownKind::IdleTelemetry); } }
            HitId::TelemetryZoneCombo => { if !was_dd { self.open_dropdown(DropdownKind::TelemetryZone); } }
            HitId::AlertZoneCombo => { if !was_dd { self.open_dropdown(DropdownKind::AlertZone); } }
            HitId::AutoFocusToggle => self.engine.update_state(|s| s.auto_focus_profiles = !s.auto_focus_profiles),
            HitId::MediaFocusCombo => { if !was_dd { self.open_dropdown(DropdownKind::MediaFocusPreset); } }
            HitId::GameFocusCombo => { if !was_dd { self.open_dropdown(DropdownKind::GameFocusPreset); } }
            HitId::ControllerToggle(i) => {
                if let Some(cid) = self.controller_list_ids.get(i).cloned() {
                    let cur = self.engine.snapshot_state().enabled_controllers.get(&cid).copied().unwrap_or(false);
                    self.engine.set_controller_enabled(&cid, !cur);
                }
            }
            HitId::ControllerDetailsBtn(i) => {
                if let Some(cid) = self.controller_list_ids.get(i).cloned() {
                    self.expanded_controller = if self.expanded_controller.as_deref() == Some(cid.as_str()) { None } else { Some(cid) };
                }
            }
            HitId::NewCtrlEnableBtn(i) => {
                if let Some((cid, _)) = self.engine.pending_new_controllers().get(i).cloned() {
                    self.engine.dismiss_new_controller(&cid, true);
                }
            }
            HitId::NewCtrlKeepOffBtn(i) => {
                if let Some((cid, _)) = self.engine.pending_new_controllers().get(i).cloned() {
                    self.engine.dismiss_new_controller(&cid, false);
                }
            }
            HitId::NoticeDismissBtn => self.engine.clear_notice(),
            HitId::RestoreBackupBtn => { let _ = self.engine.restore_backup(); }
            HitId::ResetConfigBtn => self.engine.reset_config(),
            HitId::OpenDiagBtn => { self.page = Page::Diagnostics; self.scroll_y = 0.0; }
            HitId::ExportDiagBtn => {
                let rep = self.engine.build_diagnostic_report();
                self.diag_status = Some(match crate::diagnostics::export_diagnostic_report(&rep) {
                    Ok(p) => (format!("Exported to {}", p.display()), true),
                    Err(e) => (e, false),
                });
                self.page = Page::Diagnostics;
            }
            HitId::ShowHiddenBtn => self.engine.reset_hidden_zones(),
            HitId::TrayCloseToggle => self.engine.update_state(|s| s.minimize_to_tray_on_close = !s.minimize_to_tray_on_close),
            HitId::StartupToggle => {
                let want = !is_auto_start_enabled();
                let ok = set_auto_start_enabled(want);
                self.startup_status = Some(if !ok {
                    ("Permission denied - blocked by Windows policy or security software.".into(), false)
                } else if want {
                    ("Enabled - launches silently into the tray when you sign in.".into(), true)
                } else {
                    ("Disabled - will not launch automatically at sign-in.".into(), true)
                });
            }
            HitId::PipeServerToggle => {
                let next = !self.engine.snapshot_state().pipe_server_enabled;
                self.engine.update_state(|s| s.pipe_server_enabled = next);
                if next && self.pipe.is_none() { self.pipe = Some(Self::spawn_pipe_server(self.hwnd, Arc::clone(&self.cli_queue))); }
                else if !next { self.pipe.take(); }
            }
            HitId::OpenRgbToggle => {
                self.engine.update_state(|s| s.openrgb_bridge_enabled = !s.openrgb_bridge_enabled);
                self.engine.scan_hardware();
            }
            HitId::AutoUpdateToggle => {
                let next = !self.engine.snapshot_state().auto_update_check;
                self.engine.update_state(|s| s.auto_update_check = next);
                if next { self.spawn_update_check(false); }
            }
            HitId::CheckUpdateBtn => self.spawn_update_check(false),
            HitId::ApplyUpdateBtn => self.apply_pending_update(),
            HitId::ShowChangelogBtn => {
                let avail = self.update_state.lock().ok().and_then(|u| u.available.clone());
                if let Some(info) = avail {
                    let body = if info.notes.trim().is_empty() {
                        "Bug fixes and performance improvements.".to_string()
                    } else {
                        info.notes
                    };
                    self.changelog_modal = Some((format!("What's new in v{}", info.version), body));
                } else {
                    self.changelog_modal = Some((
                        format!("What's new in v{}", env!("CARGO_PKG_VERSION")),
                        crate::updater::CURRENT_VERSION_CHANGELOG.to_string(),
                    ));
                }
            }
            HitId::ChangelogCloseBtn | HitId::ChangelogBackdrop => {
                self.changelog_modal = None;
                self.engine.update_state(|s| {
                    s.last_seen_version = Some(env!("CARGO_PKG_VERSION").to_string());
                });
            }
            HitId::EnableOpenRgbQuickBtn => {
                self.engine.update_state(|s| s.openrgb_bridge_enabled = true);
                self.engine.scan_hardware();
                if self.engine.zones(false).is_empty() {
                    self.engine.set_notice("OpenRGB bridge enabled - start OpenRGB SDK Server, then click Rescan.", false);
                }
            }
            HitId::DropdownItem(idx) => {
                if let Some(dd) = self.dropdown.take() && let Some((val, opt_id)) = dd.items.get(idx).cloned() {
                    match dd.kind {
                        DropdownKind::MasterMode => {
                            if let Some(&mm) = ZoneMasterMode::ALL.get(idx) && let Some(z) = self.selected_zone.clone() {
                                match mm {
                                    ZoneMasterMode::ProgressBar => {
                                        self.engine.ensure_lighting_ready(false);
                                        self.engine.update_state(|s| {
                                            if s.telemetry_zone_id.as_deref() == Some(z.as_str()) {
                                                s.telemetry_zone_id = None;
                                                if !s.gpu_thermal_alert_on_ring { s.telemetry_enabled = false; }
                                            }
                                            s.auto_case_progress_overlay = true;
                                            s.progress_zone_id = Some(z.clone());
                                        });
                                        self.engine.update_component(&z, true, |c| c.mode = EffectType::Off);
                                    }
                                    ZoneMasterMode::TelemetryGauge => {
                                        self.engine.ensure_lighting_ready(false);
                                        self.engine.update_state(|s| {
                                            if s.progress_zone_id.as_deref() == Some(z.as_str()) {
                                                s.progress_zone_id = None;
                                                s.auto_case_progress_overlay = false;
                                            }
                                            if s.progress_mirror_zone_id.as_deref() == Some(z.as_str()) {
                                                s.progress_mirror_zone_id = None;
                                                s.mirror_progress_to_cooler_ring = false;
                                            }
                                            if s.idle_telemetry_mode == IdleTelemetryMode::Off {
                                                s.idle_telemetry_mode = IdleTelemetryMode::SmartMax;
                                            }
                                            s.telemetry_enabled = true;
                                            s.telemetry_zone_id = Some(z.clone());
                                        });
                                        self.engine.update_component(&z, true, |c| c.mode = EffectType::Off);
                                    }
                                    other => {
                                        let eff = other.to_effect().unwrap_or(EffectType::Off);
                                        self.engine.update_state(|s| {
                                            if s.progress_zone_id.as_deref() == Some(z.as_str()) {
                                                s.progress_zone_id = None;
                                                s.auto_case_progress_overlay = false;
                                            }
                                            if s.progress_mirror_zone_id.as_deref() == Some(z.as_str()) {
                                                s.progress_mirror_zone_id = None;
                                                s.mirror_progress_to_cooler_ring = false;
                                            }
                                            if s.telemetry_zone_id.as_deref() == Some(z.as_str()) {
                                                s.telemetry_zone_id = None;
                                                if !s.gpu_thermal_alert_on_ring { s.telemetry_enabled = false; }
                                            }
                                        });
                                        if eff != EffectType::Off {
                                            self.engine.ensure_lighting_ready(eff.is_music());
                                            self.last_active_mode.insert(z.clone(), eff);
                                        }
                                        self.engine.update_component(&z, true, |c| c.mode = eff);
                                    }
                                }
                            }
                        }
                        DropdownKind::EffectMode => {
                            if let Some(&(m, _)) = EffectType::ALL.get(idx) && let Some(z) = self.selected_zone.clone() {
                                if m != EffectType::Off { self.engine.ensure_lighting_ready(m.is_music()); self.last_active_mode.insert(z.clone(), m); }
                                self.engine.update_component(&z, true, |c| c.mode = m);
                            }
                        }
                        DropdownKind::GlobalEffect => {
                            if let Some(&(m, _)) = EffectType::ALL.get(idx) {
                                self.global_effect = m;
                            }
                        }
                        DropdownKind::PresetList => {
                            self.engine.apply_preset(&val);
                            self.selected_preset = val;
                        }
                        DropdownKind::IdleTelemetry => {
                            if let Some(&m) = IdleTelemetryMode::ALL.get(idx) {
                                let zid = self.selected_zone.clone();
                                self.engine.update_state(|s| {
                                    if m == IdleTelemetryMode::Off {
                                        s.idle_telemetry_mode = IdleTelemetryMode::Off;
                                        if s.telemetry_zone_id == zid {
                                            s.telemetry_zone_id = None;
                                        }
                                        if !s.gpu_thermal_alert_on_ring {
                                            s.telemetry_enabled = false;
                                        }
                                    } else {
                                        s.idle_telemetry_mode = m;
                                        s.telemetry_enabled = true;
                                        s.telemetry_zone_id = zid;
                                    }
                                });
                            }
                        }
                        DropdownKind::MediaFocusPreset => self.engine.update_state(|s| s.media_fullscreen_preset = val),
                        DropdownKind::GameFocusPreset => self.engine.update_state(|s| s.gaming_preset = val),
                        DropdownKind::ProgressZone => self.engine.update_state(|s| s.progress_zone_id = opt_id),
                        DropdownKind::MirrorZone => self.engine.update_state(|s| { s.mirror_progress_to_cooler_ring = opt_id.is_some(); s.progress_mirror_zone_id = opt_id; }),
                        DropdownKind::TelemetryZone => self.engine.update_state(|s| s.telemetry_zone_id = opt_id),
                        DropdownKind::AlertZone => self.engine.update_state(|s| { s.gpu_thermal_alert_on_ring = opt_id.is_some(); s.thermal_alert_zone_id = opt_id; }),
                    }
                }
            }
            HitId::WizHeaderTab(i) => { if let Some(ids) = self.wizard.as_ref().map(|w| w.header_ids.clone()) && i < ids.len() { self.load_wizard_header(ids, i); } }
            HitId::WizModelRow(row) => {
                if let Some(mid) = self.wizard.as_ref().and_then(|w| w.filtered_model_ids.get(row).cloned()) && let Some(e) = self.engine.db.find(&mid).cloned() {
                    if let Some(w) = self.wizard.as_mut() {
                        if e.id == "unused" { w.model_id = Some("unused".into()); w.model_label = Some("Unused".into()); w.per_unit_leds = 0; }
                        else {
                            w.model_id = Some(e.id.clone());
                            w.model_label = Some(format!("{} {}", e.brand, e.model));
                            w.per_unit_leds = e.led_count;
                            w.kind = parse_kind(&e.default_kind);
                            if w.custom_name.starts_with("JRAINBOW") || w.custom_name.starts_with("JRGB") { w.custom_name = format!("{} {}", e.brand, e.model); }
                            w.led_count = (if w.daisy_chained { w.per_unit_leds * w.quantity } else { w.per_unit_leds }).clamp(1, w.max_leds);
                        }
                    }
                    self.sync_wizard_calibration();
                }
            }
            HitId::WizQtyMinus => { if let Some(w) = self.wizard.as_mut() { w.quantity = w.quantity.saturating_sub(1).max(1); if w.per_unit_leds > 0 { w.led_count = (if w.daisy_chained { w.per_unit_leds * w.quantity } else { w.per_unit_leds }).clamp(1, w.max_leds); } } self.sync_wizard_calibration(); }
            HitId::WizQtyPlus => { if let Some(w) = self.wizard.as_mut() { w.quantity = (w.quantity + 1).min(8); if w.per_unit_leds > 0 { w.led_count = (if w.daisy_chained { w.per_unit_leds * w.quantity } else { w.per_unit_leds }).clamp(1, w.max_leds); } } self.sync_wizard_calibration(); }
            HitId::WizChainToggle => { if let Some(w) = self.wizard.as_mut() { w.daisy_chained = !w.daisy_chained; if w.per_unit_leds > 0 { w.led_count = (if w.daisy_chained { w.per_unit_leds * w.quantity } else { w.per_unit_leds }).clamp(1, w.max_leds); } } self.sync_wizard_calibration(); }
            HitId::WizLedMinus => { if let Some(w) = self.wizard.as_mut() { w.led_count = w.led_count.saturating_sub(1).max(1); } self.sync_wizard_calibration(); }
            HitId::WizLedPlus => { if let Some(w) = self.wizard.as_mut() { w.led_count = (w.led_count + 1).min(w.max_leds); } self.sync_wizard_calibration(); }
            HitId::WizIdentifyBtn => { if let Some(zid) = self.wizard.as_ref().map(|w| w.zone_id.clone()) { self.engine.set_calibration(None); self.engine.identify_zone(&zid); } }
            HitId::WizMarkUnusedBtn => {
                if let Some(w) = self.wizard.take() {
                    self.engine.set_calibration(None);
                    self.engine.save_zone_override(&w.zone_id, ZoneOverride { display_name: Some(w.custom_name), model_id: Some("unused".into()), model_label: Some("Unused".into()), led_count: Some(1), hidden: true, configured: true, ..Default::default() });
                }
            }
            HitId::WizSaveBtn => {
                if let Some(w) = self.wizard.take() {
                    self.engine.set_calibration(None);
                    let ml = if w.quantity > 1 && w.daisy_chained { w.model_label.map(|l| format!("{}× {l}", w.quantity)) } else { w.model_label };
                    self.engine.save_zone_override(&w.zone_id, ZoneOverride { display_name: Some(w.custom_name.trim().to_string()), model_id: w.model_id, model_label: ml, led_count: Some(w.led_count), per_unit_leds: w.per_unit_leds, quantity: w.quantity, daisy_chained: w.daisy_chained, kind: Some(w.kind), hidden: false, configured: true });
                    self.selected_zone = Some(w.zone_id);
                }
            }
            HitId::WizCancelBtn | HitId::WizBackdrop => self.close_wizard(),
            HitId::StartDiscoveryBtn => {
                self.engine.scan_hardware();
                self.discovery = Some(DiscoveryModal { scroll: 0, controller_ids: Vec::new() });
            }
            HitId::DiscRescanBtn => self.engine.scan_hardware(),
            HitId::DiscCtrlToggle(i) => {
                if let Some(cid) = self.discovery.as_ref().and_then(|d| d.controller_ids.get(i)).cloned() {
                    let cur = self.engine.snapshot_state().enabled_controllers.get(&cid).copied().unwrap_or(false);
                    self.engine.set_controller_enabled(&cid, !cur);
                }
            }
            HitId::DiscConfigureCtrl(i) => {
                if let Some(cid) = self.discovery.as_ref().and_then(|d| d.controller_ids.get(i)).cloned()
                    && let Some(zid) = self.engine.zones(true).into_iter().find(|z| z.controller_id == cid && z.is_passive_header).map(|z| z.id)
                {
                    self.open_wizard(Some(&zid));
                }
            }
            HitId::DiscProgressCombo => { if !was_dd { self.open_dropdown(DropdownKind::ProgressZone); } }
            HitId::DiscCloseBtn | HitId::DiscBackdrop => self.discovery = None,
            HitId::DiscDoneBtn => {
                self.discovery = None;
                let has_any = !self.engine.controllers().is_empty();
                if has_any && !self.engine.snapshot_state().has_configured_controllers {
                    self.engine.ensure_lighting_ready(false);
                    if self.engine.all_zones_off() {
                        self.engine.apply_preset("Spider Red & Cyan");
                    }
                }
                if self.engine.user_profile_names().is_empty() {
                    let _ = self.engine.create_profile("Default");
                }
                self.in_profile = has_any;
                self.page = Page::Devices;
                self.scroll_y = 0.0;
            }
            HitId::NewProfNameBox | HitId::PresetNameBox | HitId::WizNameBox | HitId::WizSearchBox => {}
        }
        self.engine.refresh_frames_now();
        self.update_tray_tooltip();
        self.invalidate();
    }

    fn spawn_update_check(&self, silent: bool) {
        if let Ok(mut u) = self.update_state.lock() {
            if u.checking || u.downloading { return; }
            u.checking = true;
            if !silent { u.status = None; }
        }
        let state = Arc::clone(&self.update_state);
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let res = crate::updater::check_for_update(env!("CARGO_PKG_VERSION"));
            if let Ok(mut u) = state.lock() {
                u.checking = false;
                match res {
                    Ok(Some(info)) => {
                        u.status = Some((format!("Update available: v{}", info.version), true));
                        u.available = Some(info);
                    }
                    Ok(None) => {
                        u.available = None;
                        if !silent {
                            u.status = Some((format!("You're up to date (v{}).", env!("CARGO_PKG_VERSION")), true));
                        }
                    }
                    Err(e) => {
                        if !silent {
                            u.status = Some((e, false));
                        }
                    }
                }
            }
            unsafe {
                let _ = InvalidateRect(Some(HWND(hwnd_raw as *mut _)), None, false);
            }
        });
    }

    fn apply_pending_update(&mut self) {
        let info = {
            let Ok(mut u) = self.update_state.lock() else { return };
            if u.downloading { return; }
            let Some(i) = u.available.clone() else { return };
            u.downloading = true;
            u.status = Some(("Downloading update…".into(), true));
            i
        };
        let state = Arc::clone(&self.update_state);
        let hwnd_raw = self.hwnd.0 as isize;
        match crate::updater::download_and_launch_updater(&info) {
            Ok(()) => self.exit_cleanly(),
            Err(e) => {
                if let Ok(mut u) = state.lock() {
                    u.downloading = false;
                    u.status = Some((e, false));
                }
                unsafe {
                    let _ = InvalidateRect(Some(HWND(hwnd_raw as *mut _)), None, false);
                }
            }
        }
    }

    fn px_to_dip(&self, px: i32) -> f32 { px as f32 * 96.0 / self.dpi.max(96.0) }

    fn handle_tray_menu(&mut self, cmd: u32) {
        match cmd {
            TRAY_CMD_SHOW => self.restore_from_tray(),
            TRAY_CMD_SPIDER => { self.engine.apply_preset("Spider Red & Cyan"); self.selected_preset = "Spider Red & Cyan".into(); }
            TRAY_CMD_MUSIC => { self.engine.apply_preset("Music Party"); self.selected_preset = "Music Party".into(); }
            TRAY_CMD_CYBER => { self.engine.apply_preset("Cyberpunk Neon"); self.selected_preset = "Cyberpunk Neon".into(); }
            TRAY_CMD_STEALTH => { self.engine.apply_preset("Stealth White"); self.selected_preset = "Stealth White".into(); }
            TRAY_CMD_ALL_OFF => self.engine.set_all_off(),
            TRAY_CMD_EXIT => self.exit_cleanly(),
            _ => {}
        }
        self.update_tray_tooltip();
        self.invalidate();
    }
}

pub unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppState;
    if ptr.is_null() { return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }; }
    let app = unsafe { &mut *ptr };

    if app.taskbar_created_msg != 0 && msg == app.taskbar_created_msg {
        if let Some(tray) = app.tray.as_mut() {
            tray.re_add();
            app.update_tray_tooltip();
        }
        return LRESULT(0);
    }

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCCALCSIZE => {
            if wparam.0 != 0 {
                if unsafe { IsZoomed(hwnd) }.as_bool() {
                    let params = lparam.0 as *mut NCCALCSIZE_PARAMS;
                    let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
                    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                    if unsafe { GetMonitorInfoW(mon, &mut mi) }.as_bool() { unsafe { (*params).rgrc[0] = mi.rcWork; } }
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_GETMINMAXINFO => {
            let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let scale = app.dpi / 96.0;
            mmi.ptMinTrackSize.x = (1040.0 * scale) as i32;
            mmi.ptMinTrackSize.y = (680.0 * scale) as i32;
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut wr = RECT::default();
            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut wr) };
            let b = (6.0 * app.dpi / 96.0) as i32;
            if !unsafe { IsZoomed(hwnd) }.as_bool() {
                let (left, right, top, bot) = (x < wr.left + b, x >= wr.right - b, y < wr.top + b, y >= wr.bottom - b);
                if top && left { return LRESULT(HTTOPLEFT as isize); }
                if top && right { return LRESULT(HTTOPRIGHT as isize); }
                if bot && left { return LRESULT(HTBOTTOMLEFT as isize); }
                if bot && right { return LRESULT(HTBOTTOMRIGHT as isize); }
                if left { return LRESULT(HTLEFT as isize); }
                if right { return LRESULT(HTRIGHT as isize); }
                if top { return LRESULT(HTTOP as isize); }
                if bot { return LRESULT(HTBOTTOM as isize); }
            }
            let cap_h = (TOPBAR_H * app.dpi / 96.0) as i32;
            let lx = app.px_to_dip(x - wr.left);
            let ly = app.px_to_dip(y - wr.top);
            if y < wr.top + cap_h && app.hit_test(lx, ly).is_none() {
                return LRESULT(HTCAPTION as isize);
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_SIZE => {
            let (pw, ph) = ((lparam.0 & 0xFFFF) as u32, ((lparam.0 >> 16) & 0xFFFF) as u32);
            if wparam.0 == 1 { app.set_timer_rate(0); } else { app.on_resize(pw, ph); app.set_timer_rate(33); }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            app.dpi = (wparam.0 & 0xFFFF) as f32;
            if let Some(rt) = &app.rt { unsafe { rt.SetDpi(app.dpi, app.dpi); } }
            let sug = unsafe { &*(lparam.0 as *const RECT) };
            let _ = unsafe { SetWindowPlacement(hwnd, &WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, rcNormalPosition: *sug, showCmd: SW_SHOW.0 as u32, ..Default::default() }) };
            app.invalidate();
            LRESULT(0)
        }
        WM_DEVICECHANGE => {
            let ev = wparam.0 as u32;
            if ev == DBT_DEVICEARRIVAL || ev == DBT_DEVICEREMOVECOMPLETE {
                unsafe { let _ = SetTimer(Some(hwnd), TIMER_HOTPLUG_ID, 600, None); }
            }
            LRESULT(1)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe { let _ = BeginPaint(hwnd, &mut ps); }
            app.render();
            unsafe { let _ = EndPaint(hwnd, &ps); }
            LRESULT(0)
        }
        WM_PRINTCLIENT => {
            app.render_to_dc(windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _));
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_HOTPLUG_ID {
                unsafe { let _ = KillTimer(Some(hwnd), TIMER_HOTPLUG_ID); }
                app.engine.scan_hardware();
            }
            app.update_tray_tooltip();
            app.invalidate();
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mx = app.px_to_dip((lparam.0 & 0xFFFF) as i16 as i32);
            let my = app.px_to_dip(((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
            if !app.tracking_mouse {
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = unsafe { TrackMouseEvent(&mut tme) };
                app.tracking_mouse = true;
            }
            if let Some((kind, r)) = app.dragging_slider {
                app.apply_slider_drag(kind, r, mx, false);
                app.invalidate();
                return LRESULT(0);
            }
            let hit = app.hit_test(mx, my);
            let led = match hit { Some(HitId::LedDot(i)) => Some(i), _ => None };
            if app.is_dragging_paint && let Some(li) = led && let Some(n) = app.led_nodes.get(li) {
                let p = app.engine.get_config(&n.zone_id).primary_color;
                app.engine.paint_led(&n.zone_id, n.led_index, p);
            }
            if hit != app.hover_id || led != app.hover_led { app.hover_id = hit; app.hover_led = led; app.invalidate(); }
            LRESULT(0)
        }
        WM_MOUSELEAVE => { app.tracking_mouse = false; app.hover_id = None; app.hover_led = None; app.invalidate(); LRESULT(0) }
        WM_LBUTTONDOWN => {
            let mx = app.px_to_dip((lparam.0 & 0xFFFF) as i16 as i32);
            let my = app.px_to_dip(((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
            if let Some(id) = app.hit_test(mx, my) { app.handle_click(id, mx); }
            else { app.dropdown = None; app.focused_field = None; app.invalidate(); }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some((kind, r)) = app.dragging_slider.take() {
                app.apply_slider_drag(kind, r, app.px_to_dip((lparam.0 & 0xFFFF) as i16 as i32), true);
                let _ = unsafe { ReleaseCapture() };
                app.invalidate();
            } else if app.is_dragging_paint {
                app.is_dragging_paint = false;
                let _ = unsafe { ReleaseCapture() };
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => LRESULT(0),
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            if let Some(dd) = app.dropdown.as_mut() {
                let max_s = dd.items.len().saturating_sub(8);
                dd.scroll = if delta < 0 { (dd.scroll + 1).min(max_s) } else { dd.scroll.saturating_sub(1) };
                app.invalidate();
            } else if let Some(w) = app.wizard.as_mut() {
                w.list_scroll = if delta < 0 { w.list_scroll + 1 } else { w.list_scroll.saturating_sub(1) };
                app.invalidate();
            } else if let Some(d) = app.discovery.as_mut() {
                d.scroll = if delta < 0 { d.scroll + 1 } else { d.scroll.saturating_sub(1) };
                app.invalidate();
            } else {
                app.scroll_y = (app.scroll_y + if delta < 0 { 48.0 } else { -48.0 }).max(0.0);
                app.invalidate();
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let ch = wparam.0 as u16;
            if let Some(field) = app.focused_field {
                let target = match field {
                    TextFieldKind::SidebarSearch => Some(&mut app.search_query),
                    TextFieldKind::PresetName => Some(&mut app.preset_name_input),
                    TextFieldKind::NewProfileName => app.new_profile_modal.as_mut(),
                    TextFieldKind::WizardName => app.wizard.as_mut().map(|w| &mut w.custom_name),
                    TextFieldKind::WizardSearch => app.wizard.as_mut().map(|w| { w.list_scroll = 0; &mut w.search }),
                };
                if let Some(buf) = target {
                    if ch == 8 { buf.pop(); }
                    else if ch == 13 && field == TextFieldKind::NewProfileName {
                        let raw = app.new_profile_modal.take().unwrap_or_default();
                        if let Some(old) = app.renaming_profile.take() {
                            let trimmed = raw.trim().to_string();
                            let _ = app.engine.rename_custom_preset(&old, &trimmed);
                        } else {
                            let _ = app.engine.create_profile(&raw);
                            app.in_profile = true;
                            app.editing_zone = false;
                            app.scroll_y = 0.0;
                        }
                        app.focused_field = None;
                    } else if ch == 13 && field == TextFieldKind::PresetName {
                        let n = buf.trim().to_string();
                        if !n.is_empty() { app.engine.save_custom_preset(&n); app.selected_preset = n; buf.clear(); app.focused_field = None; }
                    } else if ch >= 32 && ch != 127 && buf.len() < 40 && let Some(c) = char::from_u32(ch as u32) {
                        buf.push(c);
                    }
                    app.invalidate();
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let ctrl = (unsafe { GetKeyState(0x11) } as u16 & 0x8000) != 0;
            if ctrl && wparam.0 == b'K' as usize {
                app.focused_field = Some(TextFieldKind::SidebarSearch);
                app.invalidate();
            } else if wparam.0 == 0x1B {
                if app.dropdown.is_some() { app.dropdown = None; }
                else if app.new_profile_modal.is_some() { app.new_profile_modal = None; app.renaming_profile = None; app.focused_field = None; }
                else if app.wizard.is_some() { app.close_wizard(); }
                else if app.discovery.is_some() { app.discovery = None; }
                else if !app.search_query.is_empty() && app.focused_field == Some(TextFieldKind::SidebarSearch) { app.search_query.clear(); }
                else if app.editing_zone { app.editing_zone = false; }
                else { app.focused_field = None; }
                app.invalidate();
            }
            LRESULT(0)
        }
        WM_APP_TRAY => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_LBUTTONDBLCLK || ev == WM_LBUTTONUP { app.restore_from_tray(); }
            else if ev == WM_RBUTTONUP && let Some(tray) = &app.tray { let cmd = tray.show_context_menu(); if cmd != 0 { app.handle_tray_menu(cmd); } }
            LRESULT(0)
        }
        WM_APP_CLI => {
            let pending: Vec<CliCommand> = app.cli_queue.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
            for cmd in pending { app.handle_cli(cmd); }
            LRESULT(0)
        }
        WM_CLOSE => {
            if !app.explicit_exit && app.engine.snapshot_state().minimize_to_tray_on_close { app.hide_to_tray(); } else { app.exit_cleanly(); }
            LRESULT(0)
        }
        WM_DESTROY => {
            app.set_timer_rate(0);
            unsafe { let _ = KillTimer(Some(hwnd), TIMER_HOTPLUG_ID); }
            app.engine.set_calibration(None);
            app.pipe.take();
            app.tray.take();
            app.engine.flush_pending_save();
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0); PostQuitMessage(0); }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    use crate::drivers::{ControllerDescriptor, ZoneDescriptor};
    use crate::hardware_db::SystemHardwareInfo;
    use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, RegisterClassExW, WNDCLASSEXW, WS_POPUP};

    fn save_bmp(path: &str, w: i32, h: i32, bgra: &[u8]) {
        let mut f = Vec::with_capacity(54 + bgra.len());
        f.extend_from_slice(b"BM");
        f.extend_from_slice(&((54 + bgra.len()) as u32).to_le_bytes());
        f.extend_from_slice(&0u32.to_le_bytes());
        f.extend_from_slice(&54u32.to_le_bytes());
        f.extend_from_slice(&40u32.to_le_bytes());
        f.extend_from_slice(&w.to_le_bytes());
        f.extend_from_slice(&(-h).to_le_bytes());
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&32u16.to_le_bytes());
        f.extend_from_slice(&0u32.to_le_bytes());
        f.extend_from_slice(&(bgra.len() as u32).to_le_bytes());
        f.extend_from_slice(&[0u8; 16]);
        f.extend_from_slice(bgra);
        std::fs::write(path, f).unwrap();
    }

    #[test]
    fn render_frosted_winrust_pages() {
        let out_dir = r"C:\Users\spider\.gemini\antigravity\brain\6de3814e-2822-4c24-9f7d-b7b87b72698e\scratch";
        let _ = std::fs::create_dir_all(out_dir);
        let temp_state = std::env::temp_dir().join(format!("spiderrgb_wr_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&temp_state);

        let descs = vec![
            ControllerDescriptor {
                id: "msi_1462_7c95".into(),
                name: "MSI PRO B550M-P WIFI6E (1462:7C95)".into(),
                driver_family: "MSI Mystic Light".into(),
                compatibility: crate::diagnostics::CompatibilityStatus::Tested,
                capabilities: crate::drivers::ControllerCapabilities { direct_rgb: true, per_led: true, flash_save: true, requires_external_service: false },
                pill_label: "MSI Board".into(),
                detail: "Connected".into(),
                zones: vec![
                    ZoneDescriptor { id: "msi_1462_7c95:jrainbow2".into(), controller_id: "msi_1462_7c95".into(), default_name: "JRAINBOW2 (5V ARGB)".into(), short_label: "JRAINBOW2".into(), subtitle: "5V 3-Pin ARGB • Passive".into(), kind: ZoneKind::Strip, default_led_count: 15, max_led_count: 40, is_passive_header: true },
                    ZoneDescriptor { id: "msi_1462_7c95:jrainbow1".into(), controller_id: "msi_1462_7c95".into(), default_name: "JRAINBOW1 (5V ARGB)".into(), short_label: "JRAINBOW1".into(), subtitle: "5V 3-Pin ARGB • Passive".into(), kind: ZoneKind::Strip, default_led_count: 12, max_led_count: 40, is_passive_header: true },
                    ZoneDescriptor { id: "msi_1462_7c95:onboard".into(), controller_id: "msi_1462_7c95".into(), default_name: "Motherboard Onboard".into(), short_label: "MB Onboard".into(), subtitle: "6 LEDs".into(), kind: ZoneKind::Board, default_led_count: 6, max_led_count: 6, is_passive_header: false },
                ],
            },
            ControllerDescriptor {
                id: "wraith_2516_0051".into(),
                name: "AMD Wraith Prism (2516:0051)".into(),
                driver_family: "AMD Wraith Prism".into(),
                compatibility: crate::diagnostics::CompatibilityStatus::Tested,
                capabilities: crate::drivers::ControllerCapabilities { direct_rgb: true, per_led: true, flash_save: false, requires_external_service: false },
                pill_label: "Wraith Prism".into(),
                detail: "Connected".into(),
                zones: vec![
                    ZoneDescriptor { id: "wraith_2516_0051:ring".into(), controller_id: "wraith_2516_0051".into(), default_name: "Wraith Prism Ring".into(), short_label: "Cooler Ring".into(), subtitle: "USB HID • 15 LEDs".into(), kind: ZoneKind::Ring, default_led_count: 15, max_led_count: 15, is_passive_header: false },
                ],
            },
            ControllerDescriptor {
                id: "nvapi_galax_0".into(),
                name: "NVIDIA RTX 2070 SUPER (I2C 0x23)".into(),
                driver_family: "GALAX NvAPI I2C".into(),
                compatibility: crate::diagnostics::CompatibilityStatus::Tested,
                capabilities: crate::drivers::ControllerCapabilities { direct_rgb: true, per_led: false, flash_save: false, requires_external_service: false },
                pill_label: "RTX 2070S".into(),
                detail: "Connected".into(),
                zones: vec![
                    ZoneDescriptor { id: "nvapi_galax_0:bar".into(), controller_id: "nvapi_galax_0".into(), default_name: "RTX 2070 SUPER".into(), short_label: "GPU RGB".into(), subtitle: "NvAPI I2C 0x23 • 1 LED".into(), kind: ZoneKind::GpuBar, default_led_count: 1, max_led_count: 1, is_passive_header: false },
                ],
            },
            ControllerDescriptor {
                id: "logitech_046d_c08b".into(),
                name: "Logitech G502 HERO (046D:C08B)".into(),
                driver_family: "Logitech HID++ 2.0".into(),
                compatibility: crate::diagnostics::CompatibilityStatus::Experimental,
                capabilities: crate::drivers::ControllerCapabilities { direct_rgb: true, per_led: false, flash_save: false, requires_external_service: false },
                pill_label: "G502 HERO".into(),
                detail: "Connected".into(),
                zones: vec![
                    ZoneDescriptor { id: "logitech_046d_c08b:z0".into(), controller_id: "logitech_046d_c08b".into(), default_name: "G502 HERO".into(), short_label: "G502 HERO".into(), subtitle: "HID++ 2.0 • 1 LED".into(), kind: ZoneKind::Mouse, default_led_count: 1, max_led_count: 1, is_passive_header: false },
                ],
            },
        ];

        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let hinst = GetModuleHandleW(None).unwrap().into();
            let cls = to_wide_null("SpiderRGBFrostedTest");
            RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(wnd_proc), hInstance: hinst, lpszClassName: PCWSTR(cls.as_ptr()), ..Default::default() });
            let (w, h) = (1260i32, 800i32);
            let hwnd = CreateWindowExW(Default::default(), PCWSTR(cls.as_ptr()), PCWSTR::null(), WS_POPUP, 0, 0, w, h, None, None, Some(hinst), None).unwrap();

            let mut app = AppState::new(hwnd, true);
            app.dpi = 96.0;
            app.engine = RgbEngine::new(Some(temp_state.clone()));
            app.engine.inject_mock_controllers(descs.clone(), SystemHardwareInfo { motherboard_name: "MSI B550M-P".into(), gpu_name: "NVIDIA RTX 2070 SUPER".into() });
            app.engine.apply_preset("Spider Red & Cyan");
            app.engine.update_state(|s| {
                s.auto_case_progress_overlay = true;
                s.progress_zone_id = Some("msi_1462_7c95:jrainbow2".into());
                s.telemetry_enabled = true;
                s.idle_telemetry_mode = IdleTelemetryMode::GpuLoad;
                s.telemetry_zone_id = Some("msi_1462_7c95:jrainbow1".into());
            });
            app.engine.set_external_progress(64.0, Some("Steam"), ProgressCategory::Download, false);
            app.engine.refresh_frames_now();

            let hdc = CreateCompatibleDC(None);
            let bmi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let hbm = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let old = SelectObject(hdc, hbm.into());

            app.engine.create_profile("Gaming");
            app.in_profile = true;
            let snaps = [
                (Page::Devices, false, "wr_devices.bmp"),
                (Page::Devices, true, "wr_editor.bmp"),
                (Page::Settings, false, "wr_settings.bmp"),
                (Page::Diagnostics, false, "wr_diagnostics.bmp"),
            ];
            for (pg, ed, name) in snaps {
                app.page = pg;
                app.editing_zone = ed;
                app.scroll_y = 0.0;
                app.render_to_dc(hdc);
                save_bmp(&format!("{out_dir}\\{name}"), w, h, std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize));
            }
            app.in_profile = false;
            app.page = Page::Devices;
            app.editing_zone = false;
            app.scroll_y = 0.0;
            app.render_to_dc(hdc);
            save_bmp(&format!("{out_dir}\\wr_profiles_one.bmp"), w, h, std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize));
            let _ = app.engine.duplicate_profile("Gaming");
            let _ = app.engine.create_profile("Night Stealth");
            app.engine.load_profile_for_edit("Gaming");
            app.render_to_dc(hdc);
            save_bmp(&format!("{out_dir}\\wr_profiles_multi.bmp"), w, h, std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize));
            app.engine.delete_profile("Gaming");
            app.engine.delete_profile("Gaming Copy");
            app.engine.delete_profile("Night Stealth");
            app.engine.inject_mock_controllers(Vec::new(), SystemHardwareInfo { motherboard_name: "Generic PC".into(), gpu_name: "Integrated Graphics".into() });
            app.in_profile = false;
            app.page = Page::Devices;
            app.editing_zone = false;
            app.scroll_y = 0.0;
            app.render_to_dc(hdc);
            save_bmp(&format!("{out_dir}\\wr_devices_empty.bmp"), w, h, std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize));
            app.engine.inject_mock_controllers(descs.clone(), SystemHardwareInfo { motherboard_name: "MSI B550M-P".into(), gpu_name: "NVIDIA RTX 2070 SUPER".into() });
            app.discovery = Some(DiscoveryModal { scroll: 0, controller_ids: Vec::new() });
            app.page = Page::Devices;
            app.render_to_dc(hdc);
            save_bmp(&format!("{out_dir}\\wr_discovery.bmp"), w, h, std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize));
            app.discovery = None;
            app.open_wizard(Some("msi_1462_7c95:jrainbow2"));
            app.render_to_dc(hdc);
            save_bmp(&format!("{out_dir}\\wr_wizard.bmp"), w, h, std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize));

            SelectObject(hdc, old);
            let _ = DeleteObject(hbm.into());
            let _ = DeleteDC(hdc);
            app.explicit_exit = true;
            app.pipe.take();
            app.tray.take();
            let _ = DestroyWindow(hwnd);
            drop(app);
            CoUninitialize();
        }
        let _ = std::fs::remove_file(&temp_state);
    }
}
