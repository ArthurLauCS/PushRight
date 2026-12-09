//! 设计令牌（温润圆滑 Soft Crafted）。组件里的颜色、字号、间距、圆角都从这里取，不写裸值。
//! 窗口底是最深的 canvas，各栏是浮在上面、圆角 10、彼此隔 6px 的面板；面板里靠 bg → surface → raised 的底色台阶分层，不套框。
//! 字号五档 12 / 13 / 14 / 15 / 20，单行行高 1.35、段落 1.6；圆角三档：小件 5、控件 7、面板 10。
//!
//! 中性色带一点暖，功能色语义固定（绿 成功，橙 警告，红 危险，蓝 交互）；
//! 全应用唯一的强调色取应用图标的黄色（浅色 #8a5d00，深色 #f0c23a），只用于焦点、选中标记、主按钮和链接。

use gpui::{px, rgb, App, BoxShadow, Global, Hsla, Pixels, Window, WindowAppearance};
use gpui_component::theme::{Theme, ThemeMode};

/// 全应用只用一个字族：Maple Mono CN，中英 2:1 等宽圆体，随应用打包常规和粗体两个字重。
/// 中文正好占两个英文字符宽，diff 按列算的选区和横向滚动对得齐；找不到时退回系统字体。视图代码不写字族名
pub const FONT: &str = "Maple Mono CN";

/// 元信息、行号、芯片
pub const FS_SM: Pixels = px(12.);
/// 列表行、工具栏、高密正文：界面默认字号
pub const FS_BASE: Pixels = px(13.);
/// 常规正文、AI 说明
pub const FS_MD: Pixels = px(14.);
/// 区块和卡片标题
pub const FS_LG: Pixels = px(15.);
/// 页面和对话框标题
pub const FS_XL: Pixels = px(20.);
/// 段落行高
pub const LH_BODY: f32 = 1.6;
/// 单行行高
pub const LH_LINE: f32 = 1.35;

/// 小件（标签、芯片）5，按钮、输入框 7，面板和卡片 10
pub const R_SM: Pixels = px(5.);
pub const R_MD: Pixels = px(7.);
pub const R_LG: Pixels = px(10.);
/// 面板之间、面板和窗口边缘的间隙
pub const GAP: Pixels = px(6.);
/// 窗口顶上两层：仓库页签一排（页签贴着它的底边），当前仓库的工具栏一排
pub const STRIP_H: Pixels = px(36.);
pub const BAR_H: Pixels = px(42.);
/// 面板顶上的标题栏：同一页并排的几栏标题栏高度一致，底边连成一条线
pub const HEAD_H: Pixels = px(38.);

pub const ROW: Pixels = px(28.);
/// 小号控件的高度：小按钮，以及和它们排在一行的输入框、下拉框（组件库的小号按字号算，只有 21px）
pub const CONTROL_SM: Pixels = px(24.);

#[derive(Clone)]
pub struct Palette {
    pub dark: bool,
    /// 窗口底色，面板之间的缝露出它
    pub canvas: Hsla,
    /// 底色三层：面板内容区 bg、面板标题栏和分区 surface、浮起的控件 raised
    pub bg: Hsla,
    pub surface: Hsla,
    pub raised: Hsla,
    /// 悬停底色：比 surface 再深一档，在 bg 和 surface 上都看得出
    pub hover: Hsla,
    pub border: Hsla,
    /// 悬停时的边框、竖分隔线
    pub border_strong: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    /// 强调色：焦点、选中标记、主按钮、链接。主按钮上的字用 on_accent
    pub accent: Hsla,
    pub on_accent: Hsla,
    /// 选中行的底色：强调色加透明度
    pub selection: Hsla,
    /// 比选中更淡的强调底（AI 框住的改动块），和它的描边
    pub accent_soft: Hsla,
    pub accent_border: Hsla,
    pub red: Hsla,
    pub orange: Hsla,
    pub green: Hsla,
    /// 蓝：冲突里的「我方」一侧、跳转位置
    pub blue: Hsla,
    /// 功能色的字：垫在功能色淡底上的文字和标签用这一档，对比度比功能色本身够
    pub red_text: Hsla,
    pub orange_text: Hsla,
    pub green_text: Hsla,
    pub blue_text: Hsla,
    pub on_danger: Hsla,
    /// 功能色淡底的透明度（`alpha(p.red, p.tint)`）；diff 行内改动的词用更浓的 word_tint
    pub tint: f32,
    pub word_tint: f32,
    /// diff 里的语法高亮
    pub syn_keyword: Hsla,
    pub syn_string: Hsla,
    pub syn_comment: Hsla,
    pub syn_number: Hsla,
    pub syn_function: Hsla,
    pub syn_type: Hsla,
    pub syn_variable: Hsla,
    pub syn_meta: Hsla,
    /// 用户在「差异配色」里改过就是用户选的颜色
    pub diff_added: Hsla,
    pub diff_deleted: Hsla,
    /// 提交图泳道（连线），节点本身一律用 muted
    pub lanes: [Hsla; 8],
    /// 作者色：按名字哈希取一个，同一个人在任何仓库里颜色都一样
    pub authors: [Hsla; 10],
    pub shadow: Hsla,
    pub backdrop: Hsla,
}

impl Global for Palette {}

fn h(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// 带透明度的十六进制颜色，写成 0xRRGGBBAA
fn ha(hex: u32) -> Hsla {
    gpui::rgba(hex).into()
}

/// 带透明度的颜色
pub fn alpha(color: Hsla, a: f32) -> Hsla {
    Hsla { a: color.a * a, ..color }
}

/// 浮在窗口上的东西（菜单、弹出层、对话框）的阴影；平铺的面板不用
pub fn overlay_shadow(p: &Palette) -> Vec<BoxShadow> {
    vec![BoxShadow { color: p.shadow, offset: gpui::point(px(0.), px(6.)), blur_radius: px(12.), spread_radius: px(0.), inset: false }]
}

impl Palette {
    pub fn dark() -> Palette {
        let green = h(0x4cc47a);
        let red = h(0xf26b6b);
        Palette {
            dark: true,
            canvas: h(0x0e1014),
            bg: h(0x15181f),
            surface: h(0x1b1f27),
            raised: h(0x242934),
            hover: h(0x272d39),
            border: h(0x2c3240),
            border_strong: h(0x3c4456),
            text: h(0xeef1f6),
            muted: h(0x929aa8),
            accent: h(0xf0c23a),
            on_accent: h(0x1a1608),
            selection: ha(0xf0c23a29),
            accent_soft: ha(0xf0c23a1a),
            accent_border: ha(0xf0c23a73),
            red,
            orange: h(0xe8944a),
            green,
            blue: h(0x5ea3f2),
            red_text: h(0xff9494),
            orange_text: h(0xffb470),
            green_text: h(0x6de099),
            blue_text: h(0x8cc0ff),
            on_danger: h(0x15181f),
            tint: 0.13,
            word_tint: 0.3,
            syn_keyword: h(0xff8c8c),
            syn_string: h(0x9bd0ff),
            syn_comment: h(0x858e9e),
            syn_number: h(0x82bfff),
            syn_function: h(0xf4b777),
            syn_type: h(0x7be3a4),
            syn_variable: h(0xeef1f6),
            syn_meta: h(0x82bfff),
            diff_added: green,
            diff_deleted: red,
            lanes: [0x5ea3f2, 0x4cc47a, 0xe8944a, 0x45c8d0, 0x929aa8, 0xd8b04a, 0xe37aad, 0x8a93a6].map(h),
            authors: [0xe59a7f, 0x9cc281, 0xe3bd6e, 0xc1a6e3, 0x84b1dc, 0x6fc4b5, 0xe79abb, 0xc9b98a, 0x9fb0e8, 0xd6a36a].map(h),
            shadow: ha(0x0000005c),
            backdrop: ha(0x07080a99),
        }
    }

    pub fn light() -> Palette {
        let green = h(0x1d7f48);
        let red = h(0xc9323a);
        Palette {
            dark: false,
            canvas: h(0xedede9),
            bg: h(0xffffff),
            surface: h(0xf7f7f4),
            raised: h(0xeeede8),
            hover: h(0xeae8e2),
            border: h(0xe1dfd8),
            border_strong: h(0xcbc8be),
            text: h(0x1c1e22),
            muted: h(0x5e636b),
            accent: h(0x8a5d00),
            on_accent: h(0xffffff),
            selection: ha(0x8a5d001f),
            accent_soft: ha(0x8a5d0014),
            accent_border: ha(0x8a5d0066),
            red,
            orange: h(0xb85814),
            green,
            blue: h(0x1e6bc4),
            red_text: h(0xa11c24),
            orange_text: h(0x94430a),
            green_text: h(0x146336),
            blue_text: h(0x15539c),
            on_danger: h(0xffffff),
            tint: 0.09,
            word_tint: 0.22,
            syn_keyword: h(0xc02a36),
            syn_string: h(0x164f8a),
            syn_comment: h(0x6b727d),
            syn_number: h(0x1858a8),
            syn_function: h(0x8f470c),
            syn_type: h(0x14693a),
            syn_variable: h(0x1c1e22),
            syn_meta: h(0x1858a8),
            diff_added: green,
            diff_deleted: red,
            lanes: [0x1e6bc4, 0x1d7f48, 0xb85814, 0x0e7c86, 0x6b727d, 0x8f6a00, 0xb03a7f, 0x5a6170].map(h),
            authors: [0x9a4522, 0x40682f, 0x77540a, 0x63469a, 0x2b5e93, 0x1c6c60, 0x973a66, 0x63552a, 0x4250a3, 0x84511a].map(h),
            shadow: ha(0x1818141f),
            backdrop: ha(0x1c1e2252),
        }
    }
}

pub fn palette(cx: &App) -> &Palette {
    cx.global::<Palette>()
}

/// 没手动选过主题时跟随系统
pub fn system_dark(window: &Window) -> bool {
    matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

/// 换主题或差异配色后重建调色板，并让组件库的输入框、菜单、滚动条、勾选框、悬停提示和窗口标题栏用同一套颜色
pub fn apply(dark: bool, diff: Option<(Hsla, Hsla)>, mut window: Option<&mut Window>, cx: &mut App) {
    let mut p = if dark { Palette::dark() } else { Palette::light() };
    if let Some((added, deleted)) = diff {
        p.diff_added = added;
        p.diff_deleted = deleted;
    }
    Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, window.as_deref_mut(), cx);
    // 组件库的颜色存两份（colors 和勾选框、悬停提示读的 tokens），用 update 改 colors，tokens 跟着改
    Theme::update(cx, |theme| {
        theme.font_family = FONT.into();
        theme.font_size = FS_BASE;
        theme.mono_font_family = FONT.into();
        theme.mono_font_size = FS_SM;
        theme.radius = R_MD;
        theme.radius_lg = R_LG;
        // 滚动条常驻，长列表和长 diff 一眼看出能滚、滚到了哪
        theme.scrollbar_mode = gpui_component::scroll::ScrollbarMode::Always;
        let k = &mut theme.colors;
        k.background = p.bg;
        k.foreground = p.text;
        k.border = p.border;
        k.input = p.border;
        k.ring = p.accent;
        k.caret = p.text;
        k.selection = p.selection;
        k.primary = p.accent;
        k.primary_hover = p.accent;
        k.primary_active = p.accent;
        k.primary_foreground = p.on_accent;
        k.button_primary = p.accent;
        k.button_primary_hover = p.accent;
        k.button_primary_active = p.accent;
        k.button_primary_foreground = p.on_accent;
        k.secondary = p.raised;
        k.secondary_hover = p.hover;
        k.secondary_active = p.hover;
        k.secondary_foreground = p.text;
        k.muted = p.raised;
        k.muted_foreground = p.muted;
        // 下拉框的悬停和选中项：上面是正文色的字，用淡的那档
        k.accent = p.selection;
        k.accent_foreground = p.text;
        k.popover = p.bg;
        k.popover_foreground = p.text;
        k.list = p.bg;
        k.list_hover = p.hover;
        k.list_active = p.selection;
        k.list_active_border = p.accent;
        k.danger = p.red;
        k.danger_foreground = p.on_danger;
        k.scrollbar = alpha(p.bg, 0.);
        k.scrollbar_thumb = p.border_strong;
        k.scrollbar_thumb_hover = p.muted;
        k.overlay = p.backdrop;
        k.window_border = p.border;
    });
    if let Some(window) = window {
        title_bar(dark, window);
    }
    cx.set_global(p);
}

/// 系统画的标题栏只按系统的深浅色走，这里改成跟应用主题一致
pub fn title_bar(dark: bool, window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
    let Ok(RawWindowHandle::Win32(handle)) = HasWindowHandle::window_handle(window).map(|h| h.as_raw()) else { return };
    let on = windows::core::BOOL::from(dark);
    // 设置失败只是标题栏颜色不对，不影响使用
    let _ = unsafe { DwmSetWindowAttribute(HWND(handle.hwnd.get() as _), DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, std::mem::size_of_val(&on) as u32) };
}
