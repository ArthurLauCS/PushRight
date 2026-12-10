//! 窗口的最外层：顶上一排仓库页签和全局设置，下面是当前页签的仓库页或「打开仓库」页。

use crate::diff_colors::{to_hex, DiffColors, PRESETS};
use crate::dialog::{Dialog, Field, Spec, Values};
use crate::diff_view;
use crate::git::{self, Session};
use crate::help::Help;
use crate::menu::{Item, Menu};
use crate::rules::short;
use crate::repo_view::AutoSync;
use crate::i18n::{self, t, I18n, Locale};
use crate::icons::{icon, Icon};
use crate::repo_view::RepoView;
use crate::theme::{self, palette, Palette, CONTROL_SM, FS_LG, FS_SM, FS_XL, R_LG, R_MD, R_SM, STRIP_H};
use crate::time::{self, Zone};
use crate::ui::{btn, Opt};
use crate::store;
use gpui::prelude::*;
use gpui::{actions, div, px, AnyElement, App, ClickEvent, ClipboardItem, Context, Entity, FocusHandle, FontWeight, MouseButton, MouseDownEvent, PathPromptOptions, SharedString, Subscription, Window};
use gpui_component::scroll::ScrollableElement;
use gpui_component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{IndexPath, Sizable};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

actions!(pushright, [NextTab, PrevTab, CloseTab, NewTab]);

struct Tab {
    id: u32,
    path: String,
    view: Entity<RepoView>,
}

/// 页签的自定义名字，按仓库路径记
const TAB_NAMES: &str = "tabNames";

const TAB_H: f32 = 30.;
/// 选中页签底边强调线的粗细
const TAB_LINE: f32 = 2.5;
/// 页签按内容宽，最窄到这里；页签多到排不下时再一起缩窄
const TAB_MIN: f32 = 120.;
const TAB_MAX: f32 = 280.;

/// 路径的最后一级文件夹名
pub fn folder(path: &str) -> String {
    path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(path).to_owned()
}

/// 拖动中的页签，跟着鼠标走的那块
struct DraggedTab {
    id: u32,
    name: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        div().px(px(16.)).py(px(4.)).rounded(R_MD).bg(p.raised).border_1().border_color(p.border).text_color(p.text).font_weight(FontWeight::BOLD).shadow(theme::overlay_shadow(p)).child(self.name.clone())
    }
}

pub struct PushRight {
    focus: FocusHandle,
    recent: Vec<String>,
    tabs: Vec<Tab>,
    /// 当前页签；None 时显示打开仓库页
    active: Option<u32>,
    next_id: u32,
    error: String,
    creating: bool,
    zones: Entity<SelectState<SearchableVec<Opt>>>,
    languages: Entity<SelectState<Vec<Opt>>>,
    /// 顶栏右端的设置弹层开着
    settings_open: bool,
    /// 页签栏上一帧的宽度，页签多到按 TAB_MIN 排不下时用它算一起缩到多窄
    strip_w: Rc<Cell<f32>>,
    dialog: Entity<Dialog>,
    menu: Entity<Menu>,
    help: Entity<Help>,
    _subscriptions: Vec<Subscription>,
}

const RECENT: &str = "recent";

impl PushRight {
    pub fn new(args: Vec<String>, forwarded: futures::channel::mpsc::UnboundedReceiver<Vec<String>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        apply_theme(window, cx);
        // 没手动选过主题时跟随系统；选过时系统换深浅色后会把标题栏改成系统的，下一帧改回应用主题
        let follow = cx.observe_window_appearance(window, |_, window, cx| {
            if store::get::<String>(cx, "theme").is_none() {
                apply_theme(window, cx);
            } else {
                window.on_next_frame(|window, cx| theme::title_bar(palette(cx).dark, window));
            }
        });

        let zone_opts = zone_options(cx);
        let current = cx.global::<Zone>().name.clone();
        let selected = zone_opts.iter().position(|o| o.value.as_ref() == current).unwrap_or(0);
        // 普通 Vec 的下拉框搜索不过滤，可搜索的列表要用 SearchableVec
        let zones = cx.new(|cx| SelectState::new(SearchableVec::new(zone_opts), Some(IndexPath::new(selected)), window, cx).searchable(true));
        let lang_opts = vec![Opt::new("en", "English"), Opt::new("zh-CN", "中文/Chinese")];
        let selected = if cx.global::<I18n>().locale == Locale::Zh { 1 } else { 0 };
        let languages = cx.new(|cx| SelectState::new(lang_opts, Some(IndexPath::new(selected)), window, cx));
        let subscriptions = vec![
            follow,
            cx.subscribe(&zones, |_, _, e: &SelectEvent<SearchableVec<Opt>>, cx| {
                let SelectEvent::Confirm(Some(name)) = e else { return };
                let zone = Zone::new(name);
                store::set(cx, "timeZone", &zone.name);
                cx.set_global(zone);
                cx.refresh_windows();
            }),
            cx.subscribe_in(&languages, window, |this, _, e: &SelectEvent<Vec<Opt>>, window, cx| {
                let SelectEvent::Confirm(Some(code)) = e else { return };
                let locale = Locale::from_code(code);
                store::set(cx, "locale", locale.code());
                i18n::set_locale(cx, locale);
                // 时区的第一项「跟随系统时区」换成新语言，选中的那项不变
                let zones = SearchableVec::new(zone_options(cx));
                this.zones.update(cx, |s, cx| s.set_items(zones, window, cx));
                cx.refresh_windows();
            }),
        ];

        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // 切回这个窗口时刷新当前页签
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                if let Some(tab) = this.active.and_then(|id| this.tabs.iter().find(|t| t.id == id)) {
                    tab.view.update(cx, |v, cx| {
                        if !v.busy {
                            let _ = v.refresh(false, cx);
                        }
                    });
                }
            }
        });
        let mut subscriptions = subscriptions;
        subscriptions.push(activation);
        // Esc 先收起设置弹层，再退出禅模式。用按键观察器：弹窗、菜单关掉后焦点落空，根节点收不到按键，观察器仍收得到；
        // 弹窗、菜单、下拉框自己处理的 Esc 会阻止冒泡，不会传到这里
        subscriptions.push(cx.observe_keystrokes(|this, e, window, cx| {
            if e.keystroke.key != "escape" || e.action.is_some() {
                return;
            }
            if this.settings_open {
                this.settings_open = false;
                cx.notify();
            } else if diff_view::zen(cx).is_some() {
                diff_view::set_zen(None, window, cx);
            }
        }));
        let mut this = PushRight {
            dialog: cx.new(Dialog::new),
            menu: cx.new(Menu::new),
            help: cx.new(Help::new),
            focus,
            recent: store::get(cx, RECENT).unwrap_or_default(),
            tabs: Vec::new(),
            active: None,
            next_id: 0,
            error: String::new(),
            creating: false,
            zones,
            languages,
            settings_open: false,
            strip_w: Rc::new(Cell::new(f32::MAX)),
            _subscriptions: subscriptions,
        };
        // 恢复上次的页签，再打开命令行传入的仓库
        let saved: Vec<String> = store::get(cx, "tabs").unwrap_or_default();
        let (paths, reveal) = crate::instance::parse(&args);
        this.open_repos(saved.into_iter().chain(paths).collect(), reveal, window.window_handle(), cx);
        // 再次启动的桌面版（或 VS Code 扩展）把参数交给这个窗口：打开仓库、切到前台
        let handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut forwarded = forwarded;
            while let Some(args) = forwarded.next().await {
                let (paths, reveal) = crate::instance::parse(&args);
                let _ = this.update(cx, |this, cx| this.open_repos(paths, reveal, handle, cx));
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            }
        })
        .detach();
        this
    }

    pub fn open_repo(&mut self, path: String, window: gpui::AnyWindowHandle, cx: &mut Context<Self>) {
        self.open_repos(vec![path], None, window, cx);
    }

    /// 按顺序打开一批仓库（恢复页签时顺序不变）；已经开着的同一个工作区直接切过去。
    /// `reveal`：打开后在最后一个仓库里定位到这个提交
    fn open_repos(&mut self, paths: Vec<String>, reveal: Option<String>, window: gpui::AnyWindowHandle, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        self.error.clear();
        git::bg(cx, move || paths.iter().map(|p| Session::open(p)).collect::<Vec<_>>(), move |this, results, cx| {
            let n = results.len();
            for (i, result) in results.into_iter().enumerate() {
                match result {
                    Err(e) => this.error = e,
                    Ok(session) => {
                        let view = this.add_tab(session, window, cx);
                        if let (Some(id), true) = (reveal.clone(), i + 1 == n) {
                            view.update(cx, |v, cx| v.reveal_later(id, cx));
                        }
                    }
                }
            }
            this.save_tabs(cx);
            cx.notify();
        })
        .detach();
    }

    fn add_tab(&mut self, session: Session, window: gpui::AnyWindowHandle, cx: &mut Context<Self>) -> Entity<RepoView> {
                let real = session.path();
                if let Some(tab) = self.tabs.iter().find(|t| t.path == real) {
                    self.active = Some(tab.id);
                    tab.view.clone()
                } else {
                    let id = self.next_id;
                    self.next_id += 1;
                    let session = Arc::new(session);
                    let opener = cx.entity().downgrade();
                    let handles = (self.dialog.clone(), self.menu.clone(), self.help.clone());
                    let view = window
                        .update(cx, |_, window, cx| cx.new(|cx| RepoView::new(session, opener, handles, window, cx)))
                        .expect("window");
                    self.tabs.push(Tab { id, path: real.clone(), view: view.clone() });
                    self.active = Some(id);
                    self.recent.retain(|p| *p != real);
                    self.recent.insert(0, real);
                    self.recent.truncate(10);
                    store::set(cx, RECENT, &self.recent);
                    view
                }
    }

    fn save_tabs(&self, cx: &mut App) {
        store::set(cx, "tabs", self.tabs.iter().map(|t| &t.path).collect::<Vec<_>>());
    }

    fn close(&mut self, id: u32, cx: &mut Context<Self>) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
        self.tabs.remove(i);
        if self.active == Some(id) {
            self.active = self.tabs.get(i).or_else(|| i.checked_sub(1).and_then(|j| self.tabs.get(j))).map(|t| t.id);
        }
        self.save_tabs(cx);
        cx.notify();
    }

    fn close_others(&mut self, id: u32, cx: &mut Context<Self>) {
        self.tabs.retain(|t| t.id == id);
        self.active = Some(id);
        self.save_tabs(cx);
        cx.notify();
    }

    /// 把页签 `from` 挪到 `to` 的位置：往右拖落在它后面，往左拖落在它前面
    fn move_tab(&mut self, from: u32, to: u32, cx: &mut Context<Self>) {
        let (Some(i), Some(j)) = (self.tabs.iter().position(|t| t.id == from), self.tabs.iter().position(|t| t.id == to)) else { return };
        let tab = self.tabs.remove(i);
        self.tabs.insert(j, tab);
        self.save_tabs(cx);
        cx.notify();
    }

    /// 自定义页签名字；留空恢复文件夹名
    fn rename_tab(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.tabs.iter().find(|t| t.id == id).map(|t| t.path.clone()) else { return };
        let t = t(cx);
        let current = store::get::<HashMap<String, String>>(cx, TAB_NAMES).and_then(|mut m| m.remove(&path)).unwrap_or_else(|| folder(&path));
        let spec = Spec::new(t.tabs.rename).message(format!("{}\n{}", path, t.tabs.rename_hint)).field(Field::text("name", t.tabs.name).value(current).optional());
        let rx = self.dialog.update(cx, |d, cx| d.ask(spec, window, cx));
        cx.spawn(async move |this, cx| {
            let Ok(Some(v)) = rx.await else { return };
            let name = v.text("name").trim().to_owned();
            let _ = this.update(cx, |_, cx| {
                let mut names = store::get::<HashMap<String, String>>(cx, TAB_NAMES).unwrap_or_default();
                if name.is_empty() || name == folder(&path) {
                    names.remove(&path);
                } else {
                    names.insert(path, name);
                }
                store::set(cx, TAB_NAMES, names);
                cx.notify();
            });
        })
        .detach();
    }

    fn tab_menu(&mut self, e: &MouseDownEvent, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        let t = t(cx);
        let Some(path) = self.tabs.iter().find(|t| t.id == id).map(|t| t.path.clone()) else { return };
        let me = cx.entity().downgrade();
        let act = |f: fn(&mut PushRight, u32, &mut Window, &mut Context<PushRight>)| {
            let me = me.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |this, cx| f(this, id, window, cx));
            }
        };
        let items = vec![
            Item::new(t.tabs.rename, act(|this, id, window, cx| this.rename_tab(id, window, cx))).hint(t.tabs.rename_hint),
            Item::new(t.tabs.copy_path, move |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))),
            Item::Sep,
            Item::new(t.close_tab, act(|this, id, _, cx| this.close(id, cx))),
            Item::new(t.tabs.close_others, act(|this, id, _, cx| this.close_others(id, cx))).disabled(self.tabs.len() < 2),
        ];
        self.menu.update(cx, |m, cx| m.show(e.position, items, window, cx));
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(t(cx).open_repo.into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update_in(cx, |this, window, cx| this.open_repo(path.display().to_string(), window.window_handle(), cx));
                }
            }
        })
        .detach();
    }

    /// 克隆或初始化仓库：先选父文件夹（初始化时就是仓库本身），再填地址和新文件夹名
    fn create(&mut self, clone: bool, window: &mut Window, cx: &mut Context<Self>) {
        let t = t(cx);
        let title = if clone { t.tools.clone_parent } else { t.tools.init_repo };
        let paths = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(title.into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(dir) = paths.into_iter().next().map(|p| p.display().to_string()) else { return };
            let Ok(rx) = this.update_in(cx, |this, window, cx| {
                let mut spec = Spec::new(if clone { t.tools.clone_repo } else { t.tools.init_repo }).message(dir.clone());
                if clone {
                    spec = spec.fields([Field::text("url", t.tools.url), Field::text("name", t.tools.folder_name)]);
                }
                this.dialog.update(cx, |d, cx| d.ask(spec, window, cx))
            }) else { return };
            let Ok(Some(v)) = rx.await else { return };
            let name = v.text("name");
            let bad = name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) || name == "." || name == "..";
            if clone && bad {
                let _ = this.update(cx, |this, cx| {
                    this.error = "PR_INVALID_NAME".into();
                    cx.notify();
                });
                return;
            }
            let target = if clone { format!("{dir}/{name}") } else { dir };
            let url = clone.then(|| v.text("url"));
            let _ = this.update_in(cx, |this, window, cx| {
                this.creating = true;
                this.error.clear();
                cx.notify();
                let w = window.window_handle();
                git::bg(cx, move || engine::tools::create(&target, url.as_deref()), move |this, r, cx| {
                    this.creating = false;
                    match r {
                        Ok(path) => {
                            this.open_repo(path, w, cx);
                        }
                        Err(e) => this.error = e,
                    }
                    cx.notify();
                })
                .detach();
            });
        })
        .detach();
    }

    fn auto_sync_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t = t(cx);
        let current = store::get::<AutoSync>(cx, "autoSync").unwrap_or_default();
        let spec = Spec::new(t.auto_sync_settings).message(t.auto_sync_hint).fields([Field::checkbox("refresh", t.auto_refresh, current.refresh), Field::checkbox("fetch", t.auto_fetch, current.fetch)]);
        let rx = self.dialog.update(cx, |d, cx| d.ask(spec, window, cx));
        cx.spawn(async move |_, cx| {
            if let Ok(Some(v)) = rx.await {
                cx.update(|cx| store::set(cx, "autoSync", AutoSync { refresh: v.bool("refresh"), fetch: v.bool("fetch") }));
            }
        })
        .detach();
    }

    /// 差异配色：新增、删除各一个取色器，色板里是主题原配色和几组色盲友好的预设，下方实时预览；
    /// 勾「恢复原配色」回到主题自带的绿和红
    fn diff_colors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t = t(cx);
        let base = if palette(cx).dark { Palette::dark() } else { Palette::light() };
        let current = store::get::<DiffColors>(cx, "diffColors");
        let c = current.clone().unwrap_or(DiffColors { added: to_hex(base.diff_added), deleted: to_hex(base.diff_deleted) });
        let mut swatches = vec![base.diff_added, base.diff_deleted];
        swatches.extend(PRESETS.iter().flat_map(|(_, a, d)| [a, d]).filter_map(|h| crate::diff_colors::hex(h)));
        let spec = Spec::new(t.diff_colors.title).message(t.diff_colors.hint).preview(diff_preview).fields([
            Field::checkbox("default", t.diff_colors.default, current.is_none()),
            Field::color("added", t.diff_colors.added, swatches.clone()).value(c.added),
            Field::color("deleted", t.diff_colors.deleted, swatches).value(c.deleted),
        ]);
        let rx = self.dialog.update(cx, |d, cx| d.ask(spec, window, cx));
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Some(v)) = rx.await else { return };
            let colors = (!v.bool("default")).then(|| DiffColors { added: v.text("added"), deleted: v.text("deleted") }).filter(|c| c.hsla().is_some());
            let _ = cx.update(|window, cx| {
                store::set(cx, "diffColors", colors);
                apply_theme(window, cx);
                cx.refresh_windows();
            });
        })
        .detach();
    }

    fn cycle(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            return;
        }
        let n = self.tabs.len() as isize;
        let i = self.active.and_then(|id| self.tabs.iter().position(|t| t.id == id)).map_or(0, |i| i as isize);
        self.active = Some(self.tabs[((i + step).rem_euclid(n)) as usize].id);
        cx.notify();
    }

    /// 第一层左边：仓库页签按内容宽（最窄 TAB_MIN、最宽 TAB_MAX），选中的和下面的仓库工具栏连成一块，底边一条强调色短线。
    /// 名字是自定义名或文件夹名，后面跟当前分支，多个工作树同名时也分得清。右边是深浅色切换和设置弹层的开关
    fn render_strip(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx).clone();
        let t = t(cx);
        let dark = p.dark;
        let names = store::get::<HashMap<String, String>>(cx, TAB_NAMES).unwrap_or_default();
        // 页签和「+」一起排进这一栏；排不下时页签一起缩窄，「+」始终留在窗口里
        // 宽度是上一帧量的：变了就再画一帧，首帧和改窗口大小后页签宽度才对
        let width = self.strip_w.clone();
        let measure = gpui::canvas(
            move |b, window, _| {
                let w = f32::from(b.size.width);
                if (width.get() - w).abs() > 0.5 {
                    width.set(w);
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let room = (self.strip_w.get() - f32::from(CONTROL_SM)) / self.tabs.len().max(1) as f32 - 2.;
        let tab_min = TAB_MIN.min(room).max(0.);
        let mut list = div().relative().flex().flex_1().min_w_0().h_full().items_end().gap(px(2.)).overflow_hidden().child(measure);
        for tab in &self.tabs {
            let id = tab.id;
            let active = self.active == Some(id);
            let name = names.get(&tab.path).cloned().unwrap_or_else(|| folder(&tab.path));
            let branch = tab.view.read(cx).refs.head.as_deref().map(|h| short(h).to_owned()).filter(|b| *b != name);
            let fg = if active { p.text } else { p.muted };
            let group: SharedString = format!("tab-{id}").into();
            let dragged = DraggedTab { id, name: name.clone().into() };
            list = list.child(
                div()
                    .id(("tab", id))
                    .group(group.clone())
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w(px(tab_min))
                    .max_w(px(TAB_MAX))
                    .h(px(TAB_H))
                    .pl(px(14.))
                    .pr(px(6.))
                    .rounded_t(R_LG)
                    .border_1()
                    .border_b_0()
                    .border_color(if active { p.border } else { theme::alpha(p.border, 0.) })
                    .text_color(fg)
                    .when(active, |s| s.bg(p.bg).font_weight(FontWeight::BOLD).child(div().absolute().left(px(14.)).right(px(14.)).bottom_0().h(px(TAB_LINE)).rounded(px(2.)).bg(p.accent)))
                    .when(!active, |s| s.hover(|s| s.bg(p.hover).text_color(p.text)))
                    .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(p.selection))
                    .on_drag(dragged, |d, _, _, cx| cx.new(|_| DraggedTab { id: d.id, name: d.name.clone() }))
                    .on_drop(cx.listener(move |this, d: &DraggedTab, _, cx| this.move_tab(d.id, id, cx)))
                    .tooltip({
                        let path: SharedString = tab.path.clone().into();
                        move |window, cx| gpui_component::tooltip::Tooltip::new(path.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        if e.click_count() >= 2 {
                            return this.rename_tab(id, window, cx);
                        }
                        this.active = Some(id);
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, _, cx| this.close(id, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, window, cx| this.tab_menu(e, id, window, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .overflow_hidden()
                            .child(div().min_w_0().truncate().child(name))
                            // 窄的时候先缩分支名
                            .when_some(branch, |s, b| s.child(div().min_w_0().flex_shrink(4.).truncate().text_size(FS_SM).font_weight(FontWeight::NORMAL).text_color(p.muted).child(b))),
                    )
                    .child(
                        div()
                            .id(("close", id))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(18.))
                            .rounded(R_SM)
                            .when(!active, |s| s.invisible().group_hover(group, |s| s.visible()))
                            .hover(|s| s.bg(theme::alpha(fg, 0.2)))
                            .cursor_pointer()
                            .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(t.close_tab).build(window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close(id, cx);
                            }))
                            .child(icon(Icon::Close, px(12.), fg)),
                    ),
            );
        }
        list = list.child(div().flex_none().flex().items_center().h(px(TAB_H)).child(btn("new-tab").small().quiet().icon(Icon::Plus).on(self.active.is_none()).tip(t.new_tab).on_click(cx.listener(|this, _, _, cx| {
            this.active = None;
            cx.notify();
        }))));
        let settings_open = self.settings_open;
        let tools = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .h(px(TAB_H))
            .child(btn("theme").small().quiet().icon(if dark { Icon::Sun } else { Icon::Moon }).tip(if dark { t.theme_to_light } else { t.theme_to_dark }).on_click(cx.listener(move |_, _, window, cx| set_theme(!dark, window, cx))))
            .child(btn("settings").small().quiet().icon(Icon::Gear).on(settings_open).tip(t.shell.settings).on_click(cx.listener(|this, _, _, cx| {
                this.settings_open = !this.settings_open;
                cx.notify();
            })));
        div().flex().flex_none().items_end().gap(px(8.)).h(STRIP_H).px(px(10.)).pt(STRIP_H - px(TAB_H)).bg(p.canvas).child(list).child(tools)
    }

    /// 设置弹层：语言、时区、主题、差异配色、自动同步，挂在顶栏右端的开关下面；点外面、按 Esc 或再点开关收起
    fn render_settings(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx).clone();
        let t = t(cx);
        let s = &t.shell;
        let dark = p.dark;
        // 悬停说明挂在左边的名字上：挂在下拉框上会盖住它展开后的搜索框
        let row = |label: &'static str, tip: Option<&'static str>, control: AnyElement| {
            let name = div().id(label).min_w_0().truncate().text_color(p.muted).child(label).when_some(tip, |s, tip| s.tooltip(move |window, cx| Tooltip::new(tip).build(window, cx)));
            div().flex().items_center().justify_between().gap(px(12.)).min_h(px(34.)).child(name).child(control)
        };
        let theme_btn = |id: &'static str, text: &'static str, to_dark: bool| btn(id).small().text(text).on(dark == to_dark).on_click(cx.listener(move |_, _, window, cx| set_theme(to_dark, window, cx)));
        let panel = div()
            .id("settings-panel")
            .occlude()
            .absolute()
            .top(STRIP_H)
            .right(px(10.))
            .w(px(340.))
            .flex()
            .flex_col()
            .p(px(12.))
            .bg(p.bg)
            .border_1()
            .border_color(p.border)
            .rounded(R_LG)
            .shadow(theme::overlay_shadow(&p))
            .child(div().pb(px(6.)).text_size(FS_LG).font_weight(FontWeight::BOLD).child(s.settings))
            .child(row(s.language, None, div().w(px(180.)).child(Select::new(&self.languages).small()).into_any_element()))
            .child(row(t.time_zone, Some(t.time_zone_hint), div().w(px(180.)).child(Select::new(&self.zones).small().menu_width(px(260.))).into_any_element()))
            .child(row(s.theme, None, div().flex().gap(px(4.)).child(theme_btn("theme-light", s.light, false)).child(theme_btn("theme-dark", s.dark, true)).into_any_element()))
            .child(row(
                t.diff_colors.title,
                None,
                btn("diff-colors").small().text(s.adjust).on_click(cx.listener(|this, _, window, cx| {
                    this.settings_open = false;
                    this.diff_colors(window, cx);
                }))
                .into_any_element(),
            ))
            .child(row(
                t.auto_sync_settings,
                None,
                btn("auto-sync").small().text(s.adjust).on_click(cx.listener(|this, _, window, cx| {
                    this.settings_open = false;
                    this.auto_sync_settings(window, cx);
                }))
                .into_any_element(),
            ));
        let backdrop = div().id("settings-backdrop").absolute().inset_0().occlude().on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.settings_open = false;
                cx.notify();
            }),
        );
        div().absolute().inset_0().child(backdrop).child(panel)
    }

    fn render_welcome(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx).clone();
        let t = t(cx);
        let creating = self.creating;
        // 打开应用时落在左上：标题、一句提示、操作，下面是最近打开的仓库；窗口矮时整页滚动
        let page = div()
            .max_w(px(560.))
            .p(px(24.))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.))
            .child(div().text_size(FS_XL).font_weight(FontWeight::BOLD).child(t.app_name))
            .child(div().text_color(p.muted).child(t.welcome_lead))
            .child(div().mb(px(8.)).text_color(p.muted).child(t.open_repo_hint))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(btn("open").primary().text(t.open_repo).disabled(creating).on_click(cx.listener(|this, _, window, cx| this.pick(window, cx))))
                    .child(btn("clone").text(t.tools.clone_repo).disabled(creating).on_click(cx.listener(|this, _, window, cx| this.create(true, window, cx))))
                    .child(btn("init").text(t.tools.init_repo).disabled(creating).on_click(cx.listener(|this, _, window, cx| this.create(false, window, cx)))),
            )
            .when(creating, |s| s.child(t.working))
            .when(!self.error.is_empty(), |s| s.child(div().text_color(p.red_text).child(i18n::error_text(cx, &self.error))))
            .when(!self.recent.is_empty(), |s| {
                s.child(div().mt(px(24.)).mb(px(4.)).text_size(FS_SM).text_color(p.muted).child(t.recent)).children(self.recent.iter().enumerate().map(|(i, path)| {
                    let path = path.clone();
                    // 悬停底色向两边各伸出 12，路径文字仍和上面的内容同宽
                    div()
                        .id(("recent", i))
                        .self_stretch()
                        .mx(px(-12.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(R_MD)
                        .text_size(FS_SM)
                        .truncate()
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover))
                        .child(path.clone())
                        .on_click(cx.listener(move |this, _, window, cx| this.open_repo(path.clone(), window.window_handle(), cx)))
                }))
            });
        div().flex_1().overflow_y_scrollbar().id("welcome").child(page)
    }
}

/// 时区下拉框的选项：第一项「跟随系统时区」按当前语言写，其余是时区名
fn zone_options(cx: &App) -> Vec<Opt> {
    let mut opts = vec![Opt::new("", t(cx).system_time_zone)];
    opts.extend(time::zone_names().into_iter().map(|z| Opt::new(z.clone(), z.replace('_', " "))));
    opts
}

/// 差异配色对话框里的预览：按当前选的颜色画一行新增、一行删除
fn diff_preview(v: &Values, cx: &App) -> gpui::AnyElement {
    let p = palette(cx);
    let t = t(cx);
    let base = if p.dark { Palette::dark() } else { Palette::light() };
    let pick = |key: &str, fallback| if v.bool("default") { fallback } else { crate::diff_colors::hex(&v.text(key)).unwrap_or(fallback) };
    let (added, deleted) = (pick("added", base.diff_added), pick("deleted", base.diff_deleted));
    let line = |color: gpui::Hsla, sign: &str, text: &str| {
        div().flex().items_center().h(px(22.)).bg(theme::alpha(color, 0.22)).border_l_3().border_color(color).child(div().w(px(24.)).flex().justify_center().font_weight(FontWeight::BOLD).child(sign.to_owned())).child(text.to_owned())
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(div().text_size(FS_SM).text_color(p.muted).child(t.diff_colors.preview))
        .child(
            div()
                .rounded(R_SM)
                .overflow_hidden()
                .border_1()
                .border_color(p.border)
                .bg(p.bg)
                .text_size(FS_SM)
                .child(line(deleted, "-", "let color = \"red\";"))
                .child(line(added, "+", "let color = \"blue\";")),
        )
        .when(added == deleted, |s| s.child(div().text_size(FS_SM).text_color(p.red_text).child(t.diff_colors.same)))
        .into_any_element()
}

/// 设置里选过主题就用它，否则跟随系统；差异配色叠在主题上
pub fn apply_theme(window: &mut Window, cx: &mut App) {
    let dark = match store::get::<String>(cx, "theme").as_deref() {
        Some("light") => false,
        Some("dark") => true,
        _ => theme::system_dark(window),
    };
    let diff = store::get::<DiffColors>(cx, "diffColors").and_then(|c| c.hsla());
    theme::apply(dark, diff, Some(window), cx);
}

/// 手动选定深色或浅色，之后不再跟随系统
fn set_theme(dark: bool, window: &mut Window, cx: &mut App) {
    store::set(cx, "theme", if dark { "dark" } else { "light" });
    apply_theme(window, cx);
    cx.refresh_windows();
}

impl Render for PushRight {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx).clone();
        let _ = window;
        let body = div().flex_1().min_h_0().relative().flex().flex_col();
        // 禅模式只画那个 diff 视图，顶栏和页签都不要
        let zen = diff_view::zen(cx);
        let strip = zen.is_none().then(|| self.render_strip(cx).into_any_element());
        let settings = (zen.is_none() && self.settings_open).then(|| self.render_settings(cx).into_any_element());
        let body = match (zen, self.active.and_then(|id| self.tabs.iter().find(|t| t.id == id))) {
            (Some(view), _) => body.p(theme::GAP).child(view),
            (None, Some(tab)) => body.child(tab.view.clone()),
            (None, None) => body.child(self.render_welcome(cx)),
        };
        div()
            .id("pushright")
            .key_context("PushRight")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.cycle(1, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, _, cx| this.cycle(-1, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                if let Some(id) = this.active {
                    this.close(id, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewTab, _, cx| {
                this.active = None;
                cx.notify();
            }))
            .on_mouse_move(|e, window, cx| crate::layout::on_move(e, window, cx))
            .on_mouse_up(gpui::MouseButton::Left, |_, _, cx| crate::layout::end(cx))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.canvas)
            .text_color(p.text)
            .font_family(theme::FONT)
            .text_size(theme::FS_BASE)
            .line_height(gpui::relative(theme::LH_LINE))
            .children(strip)
            .child(body)
            .children(settings)
            .child(self.help.clone())
            .child(self.dialog.clone())
            .child(self.menu.clone())
    }
}
