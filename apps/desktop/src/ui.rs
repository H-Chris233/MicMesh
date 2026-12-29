//! GPUI views hold only presentation state. The audio worker owns all settings.
use crate::{
    native,
    runtime::Hub,
    state::{Action, Device, Status, Voice},
    voice,
};
use gpui::{Context, Div, FontWeight, SharedString, Window, div, prelude::*, px, relative, rgb};
use micmesh_core::array::{Id, Role};
use micmesh_engine::policy::Transport;

const BASE: u32 = 0x111719;
const SURFACE: u32 = 0x192123;
const BORDER: u32 = 0x2c393b;
const TEXT: u32 = 0xe9f1f1;
const DIM: u32 = 0x9cacae;
const GREEN: u32 = 0x63e1b6;
const TEAL: u32 = 0x153d34;
const AMBER: u32 = 0xffc478;
const CORAL: u32 = 0xff998b;

fn row() -> Div {
    div().flex().items_center().gap_2()
}
fn line() -> Div {
    row().w_full().justify_between()
}
fn col() -> Div {
    div().flex().flex_col()
}
fn label(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(DIM))
        .child(text.into())
}
fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}
fn meter(amount: f32, accent: u32) -> Div {
    div()
        .h(px(5.))
        .w_full()
        .rounded_full()
        .bg(rgb(BORDER))
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(amount.clamp(0., 1.)))
                .bg(rgb(accent))
                .rounded_full(),
        )
}
fn area(a: u32) -> String {
    match a {
        0 => "自动分组".into(),
        1 => "书房".into(),
        2 => "客厅".into(),
        _ => format!("区域 {a}"),
    }
}
fn role(m: &Device) -> &'static str {
    if !m.allowed() {
        return "已排除";
    }
    if m.failed {
        return "无法打开";
    }
    if !m.open {
        return "待命";
    }
    match m.meter.role {
        Role::Reference => "时间参考",
        Role::Missing => "缺帧",
        Role::Idle => "候选",
        Role::Incompatible => "未对齐",
        Role::Duplicate => "重复信号",
        Role::Unstable => "分析中",
        Role::Fused => "协同",
    }
}

pub struct Console {
    hub: Hub,
    selected: Option<Id>,
    voice: bool,
    confirm: Option<&'static str>,
}

fn button(
    cx: &mut Context<Console>,
    id: &'static str,
    text: impl Into<SharedString>,
    selected: bool,
    enabled: bool,
    f: impl Fn(&mut Console, &mut Window) + 'static,
) -> gpui::Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .debug_selector(|| id.to_owned())
        .flex()
        .items_center()
        .justify_center()
        .h(px(30.))
        .px_3()
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .border_color(rgb(if selected { 0x2c7562 } else { BORDER }))
        .bg(rgb(if selected { TEAL } else { 0x212b2e }))
        .text_color(rgb(if selected { GREEN } else { TEXT }))
        .text_size(px(13.))
        .child(text)
        .when(!enabled && !selected, |b| b.opacity(0.46))
        .when(enabled, |b| {
            b.cursor_pointer()
                .hover(|s| s.bg(rgb(0x344447)))
                .on_click(cx.listener(move |me, _, win, cx| {
                    f(me, win);
                    cx.notify();
                }))
        })
}

impl Console {
    pub fn new(hub: Hub, voice: bool) -> Self {
        Self {
            hub,
            selected: None,
            voice,
            confirm: None,
        }
    }
    fn input_list(
        &self,
        s: &Status,
        chosen: Option<Id>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        col()
            .w(px(332.))
            .flex_shrink_0()
            .h_full()
            .gap_3()
            .child(line().child(title("输入设备")).child(label(format!(
                "{} 支已加入",
                s.devices.iter().filter(|d| d.allowed()).count()
            ))))
            .child(
                col()
                    .id("inputs")
                    .overflow_y_scroll()
                    .min_h_0()
                    .flex_1()
                    .gap_2()
                    .when(s.devices.is_empty(), |l| {
                        l.child(label("暂无输入设备。接入 USB 麦克风后会自动发现。").p_4())
                    })
                    .children(s.devices.iter().map(|d| {
                        let id = d.key;
                        let selected = Some(id) == chosen;
                        let level = d.meter.dbfs;
                        let active = d.open && level > -105.;
                        let weight = if d.open && s.state.program() && d.meter.weight > 0.0001 {
                            format!("{:.0}%", d.meter.weight * 100.)
                        } else {
                            role(d).into()
                        };
                        let db = if active {
                            format!("{level:.0} dBFS")
                        } else {
                            "—".into()
                        };
                        let lag = d
                            .meter
                            .lag
                            .map(|x| format!("{:+.2} ms", x / 16.))
                            .unwrap_or_else(|| "—".into());
                        col()
                            .id(("device", id as usize))
                            .cursor_pointer()
                            .p_3()
                            .gap_2()
                            .rounded_lg()
                            .border_1()
                            .flex_shrink_0()
                            .bg(rgb(if selected { 0x1b312f } else { SURFACE }))
                            .border_color(rgb(if selected { 0x469682 } else { BORDER }))
                            .hover(|h| h.border_color(rgb(GREEN)))
                            .on_click(cx.listener(move |me, _, _, cx| {
                                if me.selected != Some(id) {
                                    me.hub.send(Action::Listen(None));
                                }
                                me.selected = Some(id);
                                me.confirm = None;
                                cx.notify();
                            }))
                            .child(
                                line()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .truncate()
                                            .child(d.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(13.))
                                            .text_color(rgb(if d.meter.weight > 0. {
                                                GREEN
                                            } else {
                                                DIM
                                            }))
                                            .child(weight),
                                    ),
                            )
                            .child(meter(
                                if active { (level + 60.) / 60. } else { 0. },
                                if level > -6. { AMBER } else { GREEN },
                            ))
                            .child(
                                line()
                                    .child(label(format!(
                                        "{}  ·  {}",
                                        d.kind_label(),
                                        area(d.config.area)
                                    )))
                                    .child(label(format!("{db}    {lag}"))),
                            )
                    })),
            )
    }

    fn details(&self, s: &Status, d: &Device, cx: &mut Context<Self>) -> impl IntoElement {
        let id = d.key;
        let pref = d.config;
        let change = move |me: &Self, p| me.hub.send(Action::Change(id, p));
        let usable = d.allowed();
        let monitor = s.monitor == Some(id);
        let listening = usable
            && s.phones
            && s.prefs.enabled
            && s.access == 1
            && !s.prefs.muted
            && s.enrollment.is_none();
        let low = d.bins[..8].iter().copied().fold(0., f32::max);
        let hint = if !d.open {
            "未采集"
        } else if d.meter.dbfs > -6. {
            "接近削波，请降低输入增益"
        } else if low > 0.7 {
            "低频能量较高"
        } else {
            role(d)
        };
        let use_label = match pref.include {
            Some(true) => "使用方式 · 手动加入",
            Some(false) => "使用方式 · 已排除",
            None => "使用方式",
        };
        let can_change = !matches!(d.kind, Transport::Own | Transport::Aggregate);
        let lock = s.prefs.locked;
        let mut detail = col()
            .gap_3()
            .child(
                line()
                    .child(title(d.name.clone()).truncate())
                    .child(label(format!("时钟 {:+.0} ppm", d.ppm)).flex_shrink_0()),
            )
            .child(
                col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .gap(px(3.))
                            .h(px(98.))
                            .w_full()
                            .items_end()
                            .children(d.bins.iter().enumerate().map(|(k, x)| {
                                div().flex_1().h(px(2. + x * 95.)).rounded_sm().bg(rgb(
                                    if *x <= 0.01 {
                                        BORDER
                                    } else if k < 8 && low > 0.7 {
                                        AMBER
                                    } else {
                                        GREEN
                                    },
                                ))
                            })),
                    )
                    .child(
                        line().children(["63 Hz", "250", "1k", "4k", "8k"].into_iter().map(label)),
                    ),
            )
            .child(
                line()
                    .child(label(hint).text_color(rgb(if low > 0.7 { AMBER } else { DIM })))
                    .child(label(format!(
                        "融合权重 {:.0}%",
                        if s.state.program() {
                            100. * d.meter.weight
                        } else {
                            0.
                        }
                    ))),
            )
            .child(div().h(px(1.)).bg(rgb(BORDER)))
            .child(
                line().child(label("增益")).child(
                    row()
                        .child(button(
                            cx,
                            "minus",
                            "−",
                            false,
                            pref.gain > -18,
                            move |me, _| {
                                change(
                                    me,
                                    crate::state::DevicePref {
                                        gain: pref.gain - 1,
                                        ..pref
                                    },
                                )
                            },
                        ))
                        .child(
                            div()
                                .w(px(58.))
                                .text_center()
                                .text_color(rgb(GREEN))
                                .child(format!("{:+} dB", pref.gain)),
                        )
                        .child(button(
                            cx,
                            "plus",
                            "＋",
                            false,
                            pref.gain < 6,
                            move |me, _| {
                                change(
                                    me,
                                    crate::state::DevicePref {
                                        gain: pref.gain + 1,
                                        ..pref
                                    },
                                )
                            },
                        ))
                        .child(button(
                            cx,
                            "reset",
                            "归零",
                            false,
                            pref.gain != 0,
                            move |me, _| change(me, crate::state::DevicePref { gain: 0, ..pref }),
                        )),
                ),
            )
            .child(
                line().child(label(use_label)).child(
                    row()
                        .child(button(
                            cx,
                            "auto",
                            if pref.include.is_some() {
                                "恢复自动"
                            } else {
                                "自动"
                            },
                            pref.include.is_none(),
                            can_change && pref.include.is_some(),
                            move |me, _| {
                                change(
                                    me,
                                    crate::state::DevicePref {
                                        include: None,
                                        ..pref
                                    },
                                )
                            },
                        ))
                        .child(button(
                            cx,
                            "toggle",
                            if usable {
                                "排除设备"
                            } else {
                                "加入设备"
                            },
                            false,
                            can_change,
                            move |me, _| {
                                change(
                                    me,
                                    crate::state::DevicePref {
                                        include: Some(!usable),
                                        ..pref
                                    },
                                )
                            },
                        ))
                        .child(button(
                            cx,
                            "prefer",
                            "优先使用",
                            pref.preferred,
                            usable,
                            move |me, _| {
                                change(
                                    me,
                                    crate::state::DevicePref {
                                        preferred: !pref.preferred,
                                        ..pref
                                    },
                                )
                            },
                        )),
                ),
            )
            .child(
                line().child(label("归属区域")).child(
                    row()
                        .child(button(
                            cx,
                            "area-minus",
                            "−",
                            false,
                            pref.area > 0,
                            move |me, _| {
                                change(
                                    me,
                                    crate::state::DevicePref {
                                        area: pref.area.saturating_sub(1),
                                        ..pref
                                    },
                                )
                            },
                        ))
                        .child(div().text_center().w(px(68.)).child(area(pref.area)))
                        .child(button(cx, "area-plus", "＋", false, true, move |me, _| {
                            change(
                                me,
                                crate::state::DevicePref {
                                    area: pref.area.saturating_add(1),
                                    ..pref
                                },
                            )
                        }))
                        .child(button(
                            cx,
                            "lock",
                            if lock.is_some() {
                                "恢复跟随"
                            } else {
                                "锁定区域"
                            },
                            lock.is_some(),
                            pref.area > 0 || lock.is_some(),
                            move |me, _| {
                                me.hub.send(Action::Lock(if lock.is_some() {
                                    None
                                } else {
                                    Some(pref.area)
                                }))
                            },
                        )),
                ),
            )
            .child(
                line()
                    .child(label(if s.phones {
                        "只送到本机耳机"
                    } else {
                        "请先连接可识别的耳机"
                    }))
                    .child(button(
                        cx,
                        "monitor",
                        if monitor {
                            "停止试听"
                        } else {
                            "独立试听"
                        },
                        monitor,
                        monitor || listening,
                        move |me, _| me.hub.send(Action::Listen((!monitor).then_some(id))),
                    )),
            );
        if !can_change {
            detail = detail.child(label("聚合输入可能形成回路，已排除。"));
        } else if matches!(
            d.kind,
            Transport::Bluetooth | Transport::Continuity | Transport::Unknown | Transport::Virtual
        ) {
            detail = detail.child(label(
                "此类输入默认不启用。使用蓝牙麦可能影响耳机播放音质。",
            ));
        }
        detail
    }

    fn voice_view(&self, s: &Status, cx: &mut Context<Self>) -> impl IntoElement {
        let allowed = voice::SUPPORTED && !s.demo;
        let listening = s.enrollment.is_some();
        let state = if s.voice_ready {
            "声纹可用"
        } else if allowed {
            "未载入声纹"
        } else if s.demo {
            "演示模式 · 不使用真实录音"
        } else {
            "当前构建未包含本地声纹模型"
        };
        let mode = s.prefs.voice;
        let confirm = self.confirm;
        let can_enroll = allowed
            && s.prefs.enabled
            && !s.prefs.muted
            && s.access == 1
            && s.devices.iter().any(Device::allowed);
        let modes = row().children(
            [
                ("natural-off", Voice::Off),
                ("natural", Voice::Natural),
                ("strict", Voice::Strict),
            ]
            .map(|(id, value)| {
                button(
                    cx,
                    id,
                    value.label(),
                    mode == value,
                    !listening && (allowed || value == Voice::Off),
                    move |me, _| {
                        me.confirm = None;
                        me.hub.send(Action::Voice(value));
                    },
                )
            }),
        );
        let enroll_label = if listening {
            "取消录入"
        } else if confirm == Some("enroll") {
            "确认开始录音"
        } else {
            "录入我的声音"
        };
        let enroll = button(
            cx,
            "enroll",
            enroll_label,
            confirm == Some("enroll"),
            listening || can_enroll,
            move |me, _| {
                if listening {
                    me.confirm = None;
                    me.hub.send(Action::Cancel);
                } else if confirm == Some("enroll") {
                    me.confirm = None;
                    me.hub.send(Action::Enroll);
                } else {
                    me.confirm = Some("enroll");
                }
            },
        );
        let deleting = confirm == Some("delete");
        let forget = button(
            cx,
            "forget",
            if deleting {
                "确认删除并静音"
            } else {
                "删除声纹"
            },
            deleting,
            !s.demo && !listening,
            move |me, _| {
                if deleting {
                    me.confirm = None;
                    me.hub.send(Action::Forget);
                } else {
                    me.confirm = Some("delete");
                }
            },
        );
        let mut panel = col()
            .gap_4()
            .child(title("本地声纹"))
            .child(label(state))
            .child(modes);
        panel=panel.child(label("自然跟随优先保持对话连续。严格档增加约 1.15 秒延迟，未确认的语音保持静音，短句可能整句丢失。"));
        panel = panel
            .child(label(
                "录音回放或一起说话的旁人可能被放行。请勿依赖声纹保护隐私。",
            ))
            .child(div().h(px(1.)).bg(rgb(BORDER)))
            .child(title("录入与删除"));
        panel=panel.child(label("请在安静的环境中讲话 6 秒。录入时会议静音，原音不写入文件，声音特征仅保存到本机钥匙串。"));
        if let Some(n) = s.enrollment {
            let message = if n < voice::ENROLL_TICKS {
                "请持续讲话…"
            } else {
                "正在分析…"
            };
            panel = panel
                .child(meter(n as f32 / voice::ENROLL_TICKS as f32, GREEN))
                .child(label(message));
        }
        panel.child(row().flex_wrap().child(enroll).child(forget))
    }
}

impl Render for Console {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.hub.status();
        let p = &s.prefs;
        let single_source = p.single_source;
        let selected = s
            .devices
            .iter()
            .find(|v| Some(v.key) == self.selected)
            .or_else(|| s.devices.first());
        let (enabled, warm, muted, access, demo) = (p.enabled, p.warm, p.muted, s.access, s.demo);
        let lamp = if muted {
            CORAL
        } else if s.connected {
            GREEN
        } else {
            AMBER
        };
        let label_mode = if s.demo {
            "模拟输入 · 无真实收音"
        } else if !s.driver {
            "虚拟输入未就绪"
        } else {
            "系统虚拟输入"
        };
        let mut body = col()
            .size_full()
            .bg(rgb(BASE))
            .text_color(rgb(TEXT))
            .text_size(px(14.))
            .line_height(px(20.));
        body =
            body.child(
                line()
                    .px_5()
                    .py_4()
                    .bg(rgb(SURFACE))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        row()
                            .gap_3()
                            .child(row().gap(px(3.)).children(
                                [10., 21., 14., 26., 11.].map(|h| {
                                    div().w(px(3.)).h(px(h)).rounded_full().bg(rgb(GREEN))
                                }),
                            ))
                            .child(
                                div()
                                    .text_size(px(19.))
                                    .font_weight(FontWeight::BOLD)
                                    .child("MicMesh"),
                            )
                            .child(label(label_mode)),
                    )
                    .child(
                        row()
                            .child(button(
                                cx,
                                "audio",
                                "输入阵列",
                                !self.voice,
                                true,
                                |me, _| {
                                    me.voice = false;
                                    me.confirm = None;
                                },
                            ))
                            .child(button(cx, "voice", "声纹", self.voice, true, |me, _| {
                                me.voice = true;
                                me.confirm = None;
                                me.hub.send(Action::Listen(None));
                            }))
                            .child(button(
                                cx,
                                "hide",
                                "收回菜单栏",
                                false,
                                true,
                                |_, window| window.remove_window(),
                            )),
                    ),
            );
        body = body.child(
            line()
                .px_5()
                .py_3()
                .child(
                    row()
                        .child(div().size(px(8.)).rounded_full().bg(rgb(lamp)))
                        .child(title(s.headline()))
                        .child(label(s.detail()).truncate()),
                )
                .child(
                    row()
                        .flex_shrink_0()
                        .child(button(
                            cx,
                            "enable",
                            if access != 1 && enabled {
                                "检查授权"
                            } else if enabled {
                                "停用"
                            } else {
                                "启用麦克风"
                            },
                            false,
                            !demo,
                            move |me, _| {
                                if access != 1 {
                                    native::request_access();
                                }
                                me.hub.send(Action::Enable(!enabled || access != 1));
                            },
                        ))
                        .child(button(
                            cx,
                            "warm",
                            if warm {
                                "关闭预热"
                            } else if self.confirm == Some("warm") {
                                "确认一直用麦"
                            } else {
                                "持续预热"
                            },
                            warm || self.confirm == Some("warm"),
                            warm || enabled && !muted,
                            move |me, _| {
                                if warm || me.confirm == Some("warm") {
                                    me.confirm = None;
                                    me.hub.send(Action::Warm(!warm));
                                } else {
                                    me.confirm = Some("warm");
                                }
                            },
                        ))
                        .child(button(
                            cx,
                            "mute",
                            if muted {
                                "解除静音"
                            } else {
                                "全局静音"
                            },
                            muted,
                            true,
                            move |me, _| me.hub.send(Action::Mute(!muted)),
                        )),
                ),
        );
        if let Some(issue) = &s.issue {
            body = body.child(
                line()
                    .px_5()
                    .pb_2()
                    .child(label(issue.clone()).text_color(rgb(AMBER)))
                    .child(button(cx, "clear", "关闭提示", false, true, |me, _| {
                        me.hub.send(Action::ResetError)
                    })),
            );
        }
        let panel = col()
            .id("detail-panel")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER))
            .rounded_lg()
            .p_4();
        let panel = if self.voice {
            panel.child(self.voice_view(&s, cx))
        } else if let Some(d) = selected {
            panel.child(self.details(&s, d, cx))
        } else {
            panel
                .child(title("等待麦克风"))
                .child(label("接入麦克风后会自动更新列表，蓝牙和接力麦需手动加入。").mt_3())
        };
        body.child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .px_5()
                .pb_4()
                .gap_5()
                .child(self.input_list(&s, selected.map(|d| d.key), cx))
                .child(panel),
        )
        .child(
            line()
                .bg(rgb(SURFACE))
                .px_5()
                .py_3()
                .border_t_1()
                .border_color(rgb(BORDER))
                .child(
                    row()
                        .child(label(if s.demo {
                            "模拟输出"
                        } else {
                            "会议输出"
                        }))
                        .child(
                            div()
                                .w(px(76.))
                                .child(meter(if s.connected { s.peak.sqrt() } else { 0. }, GREEN)),
                        )
                        .child(label(if s.connected {
                            format!("{} 路参与", s.contributors())
                        } else {
                            "无输出".into()
                        })),
                )
                .child(
                    row()
                        .gap_1()
                        .child(button(
                            cx,
                            "adaptive",
                            "自适应融合",
                            !single_source,
                            s.enrollment.is_none(),
                            |me, _| me.hub.send(Action::SingleSource(false)),
                        ))
                        .child(button(
                            cx,
                            "select",
                            "单麦择优",
                            single_source,
                            s.enrollment.is_none(),
                            |me, _| me.hub.send(Action::SingleSource(true)),
                        )),
                )
                .map(|footer| {
                    if let Some(a) = p.locked {
                        footer.child(button(
                            cx,
                            "unlock-area",
                            format!("解锁{}", area(a)),
                            true,
                            true,
                            |me, _| me.hub.send(Action::Lock(None)),
                        ))
                    } else {
                        footer.child(label("自动跟随"))
                    }
                })
                .child(label(format!("声纹 · {}", p.voice.label())))
                .child(
                    label(
                        s.monitor
                            .and_then(|id| s.devices.iter().find(|d| d.key == id))
                            .map_or_else(
                                || "耳机 · 未试听".to_string(),
                                |d| format!("试听 · {}", d.name),
                            ),
                    )
                    .truncate(),
                ),
        )
    }
}
