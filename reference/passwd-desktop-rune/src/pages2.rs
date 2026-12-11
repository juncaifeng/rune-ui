//! 页面：TOTP、安全审计、设置、自定义类型、从云端恢复。
use rune::tok::{self, type_, Theme};
use rune::{El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Field, Kit, TextInput};

use crate::pages::page_frame;
use crate::state::{State, TotpForm};

fn section(title: &str, t: Theme) -> El {
    text(title).font(type_::BODY).color(t.text)
}

fn line(s: &str, t: Theme) -> El {
    text(s).font(type_::LABEL).color(t.text_secondary)
}

fn text_field(label: &str, edit: &rune::TextEdit, get: fn(&mut State) -> &mut rune::TextEdit, k: &Kit) -> El {
    Field::new()
        .label(label)
        .control(TextInput::new(edit).on_edit(get).build(k))
        .build(k)
}

pub fn totp_page(s: &State, t: Theme, k: &Kit) -> El {
    let mut body = col()
        .w_full()
        .h_full()
        .padding(20.0)
        .gap(10.0)
        .fill(t.card)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(section("TOTP 验证码", t).grow(1.0))
                .child(
                    Button::new("刷新")
                        .on_press(|s: &mut State| s.refresh_totp_codes())
                        .build(k),
                )
                .child(
                    Button::new("添加")
                        .on_press(|s: &mut State| s.totp_form = Some(TotpForm::new()))
                        .build(k),
                ),
        )
        .child(line(s.status.as_str(), t))
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    TextInput::new(&s.totp_uri)
                        .width(Some(360.0))
                        .placeholder("otpauth://totp/...")
                        .on_edit(|s: &mut State| &mut s.totp_uri)
                        .build(k),
                )
                .child(
                    Button::new("从 URI 导入")
                        .on_press(|s: &mut State| s.import_totp_uri())
                        .build(k),
                ),
        );

    if let Some(form) = &s.totp_form {
        body = body
            .child(text_field("服务", &form.issuer, |s| {
                &mut s.totp_form.as_mut().expect("totp").issuer
            }, k))
            .child(text_field("账号", &form.account, |s| {
                &mut s.totp_form.as_mut().expect("totp").account
            }, k))
            .child(text_field("Secret（Base32）", &form.secret, |s| {
                &mut s.totp_form.as_mut().expect("totp").secret
            }, k))
            .child(
                row()
                    .gap(8.0)
                    .child(
                        Button::new("保存")
                            .on_press(|s: &mut State| s.add_totp())
                            .build(k),
                    )
                    .child(
                        Button::new("取消")
                            .on_press(|s: &mut State| s.totp_form = None)
                            .build(k),
                    ),
            );
    }

    let mut list = col().gap(6.0);
    if s.totp.is_empty() {
        list = list.child(line("暂无 TOTP 条目", t));
    }
    for entry in &s.totp {
        let id = entry.id.clone();
        let code = s
            .totp_codes
            .iter()
            .find(|(eid, _)| eid == &entry.id)
            .map(|(_, c)| c.clone())
            .unwrap_or_else(|| "------".to_string());
        list = list.child(
            row()
                .key(format!("totp-{}", entry.id))
                .h(52.0)
                .px(12.0)
                .gap(12.0)
                .center_y()
                .radius(8.0)
                .fill(t.control_off)
                .child(el().size(30.0, 30.0).radius(8.0).fill(tok::accent(0, false)))
                .child(
                    col()
                        .grow(1.0)
                        .gap(2.0)
                        .child(text(entry.issuer.as_str()).font(type_::BODY).color(t.text))
                        .child(text(entry.account.as_str()).font(type_::LABEL).color(t.text_secondary)),
                )
                .child(text(code.as_str()).font(type_::TITLE).color(t.text))
                .child(
                    Button::new("删除")
                        .on_press(move |s: &mut State| s.delete_totp(id.clone()))
                        .build(k),
                ),
        );
    }
    body = body.child(list.scroll(ScrollSpec::default()).grow(1.0).min_h(0.0));
    page_frame(s, body, t, k)
}

pub fn audit_page(s: &State, t: Theme, k: &Kit) -> El {
    let mut body = col()
        .w_full()
        .h_full()
        .padding(20.0)
        .gap(10.0)
        .fill(t.card)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(section("安全审计", t).grow(1.0))
                .child(
                    Button::new("重新审计")
                        .on_press(|s: &mut State| s.load_audit())
                        .build(k),
                ),
        );
    match &s.audit {
        None => body = body.child(line("点击「重新审计」生成报告", t)),
        Some(a) => {
            body = body
                .child(
                    row()
                        .gap(12.0)
                        .center_y()
                        .child(
                            text(format!("{}", a.security_score))
                                .font(type_::TITLE)
                                .color(tok::accent(0, false)),
                        )
                        .child(line(&format!("评分 / 等级：{} / {}", a.security_score, a.security_level), t)),
                )
                .child(line(
                    &format!(
                        "弱密码 {} · 重复 {} · 旧密码 {} · MFA 覆盖 {}%",
                        a.summary.weak_count, a.summary.reused_count, a.summary.old_count,
                        a.mfa_coverage.coverage_percent
                    ),
                    t,
                ))
                .child(line(
                    &format!(
                        "主密码强度：{}（{}）",
                        a.master_password.strength, a.master_password.recommendation
                    ),
                    t,
                ));
            for w in a.weak_passwords.iter().take(8) {
                body = body.child(line(
                    &format!("弱密码：{}（{} bits，{}）", w.title, w.entropy_bits as u32, w.estimated_crack_time),
                    t,
                ));
            }
            for r in a.reused_passwords.iter().take(5) {
                body = body.child(line(
                    &format!("重复密码 ×{}：{}", r.count, r.items.join("、")),
                    t,
                ));
            }
            for o in a.old_passwords.iter().take(5) {
                body = body.child(line(
                    &format!("旧密码：{}（{} 天未改）", o.title, o.days_old),
                    t,
                ));
            }
        }
    }
    page_frame(s, body, t, k)
}

/// 密码生成器：随机密码 / BIP39 口令短语，可复制或直接填入新条目。
pub fn generator_page(s: &State, t: Theme, k: &Kit) -> El {
    let bits = s.gen.entropy_bits();
    let (strength_label, advice) = passwd_core::generator::strength(bits);

    let mut body = col()
        .w_full()
        .h_full()
        .padding(24.0)
        .gap(10.0)
        .fill(t.card)
        .child(section("密码生成器", t))
        .child(line("本机使用系统随机源生成，不上传、不落盘。", t))
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new(if s.gen.phrase { "随机密码" } else { "随机密码 ✓" })
                        .on_press(|s: &mut State| s.gen_set_phrase(false))
                        .build(k)
                        .key("gen-mode-password"),
                )
                .child(
                    Button::new(if s.gen.phrase { "口令短语 ✓" } else { "口令短语" })
                        .on_press(|s: &mut State| s.gen_set_phrase(true))
                        .build(k)
                        .key("gen-mode-phrase"),
                ),
        );

    if s.gen.phrase {
        body = body
            .child(
                row()
                    .gap(6.0)
                    .center_y()
                    .child(line("词数", t))
                    .child(
                        Button::new("−")
                            .on_press(|s: &mut State| s.gen_words(-1))
                            .build(k)
                            .key("gen-words-minus"),
                    )
                    .child(
                        text(format!("{}", s.gen.words))
                            .font(type_::BODY)
                            .color(t.text)
                            .key("gen-words"),
                    )
                    .child(
                        Button::new("+")
                            .on_press(|s: &mut State| s.gen_words(1))
                            .build(k)
                            .key("gen-words-plus"),
                    ),
            )
            .child(line(
                "词表：BIP39 英文 2048 词，每个词约 11 bit 熵，用 - 连接。",
                t,
            ));
    } else {
        body = body
            .child(
                row()
                    .gap(6.0)
                    .center_y()
                    .child(line("长度", t))
                    .child(
                        Button::new("−")
                            .on_press(|s: &mut State| s.gen_length(-1))
                            .build(k)
                            .key("gen-len-minus"),
                    )
                    .child(
                        text(format!("{}", s.gen.length))
                            .font(type_::BODY)
                            .color(t.text)
                            .key("gen-length"),
                    )
                    .child(
                        Button::new("+")
                            .on_press(|s: &mut State| s.gen_length(1))
                            .build(k)
                            .key("gen-len-plus"),
                    ),
            );
        let mut classes = row().gap(8.0);
        for (label, on, code) in [
            ("小写 a-z", s.gen.lower, 0u8),
            ("大写 A-Z", s.gen.upper, 1),
            ("数字 0-9", s.gen.digits, 2),
            ("符号 !@#", s.gen.symbols, 3),
        ] {
            let text_label = if on {
                format!("{label} ✓")
            } else {
                label.to_string()
            };
            classes = classes.child(
                Button::new(text_label)
                    .on_press(move |s: &mut State| s.gen_toggle(code))
                    .build(k),
            );
        }
        body = body.child(classes).child(
            // 放在 row 里，按钮按内容宽度收缩，不会被拉成整行。
            row().child(
                Button::new(if s.gen.avoid_ambiguous {
                    "避免易混淆字符（Il1O0o）：开"
                } else {
                    "避免易混淆字符（Il1O0o）：关"
                })
                .on_press(|s: &mut State| s.gen_toggle(4))
                .build(k)
                .key("gen-avoid"),
            ),
        );
    }

    body = body
        .child(el().w_full().h(1.0).fill(t.control_off))
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .gap(2.0)
                        .child(
                            text(s.gen.output.as_str())
                                .font(type_::TITLE)
                                .color(t.text)
                                .wrap_anywhere()
                                .key("gen-output"),
                        )
                        .child(
                            text(format!("{strength_label} · {bits:.0} bit"))
                                .font(type_::LABEL)
                                .color(tok::accent(0, false))
                                .key("gen-strength"),
                        ),
                )
                .child(
                    Button::new(if s.gen.copied { "已复制 ✓" } else { "复制" })
                        .variant(if s.gen.copied {
                            ButtonVariant::Submit
                        } else {
                            ButtonVariant::Outline
                        })
                        .on_press_tx(|s: &mut State, tx: &mut Tx| {
                            if s.gen.output.is_empty() {
                                return;
                            }
                            tx.copy_secret(s.gen.output.clone(), std::time::Duration::from_secs(30));
                            s.gen.copied = true;
                            s.status = "已复制，30 秒后自动清空剪贴板".to_string();
                        })
                        .build(k)
                        .key("gen-copy"),
                ),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("重新生成")
                        .variant(ButtonVariant::Submit)
                        .on_press(|s: &mut State| s.gen_regen())
                        .build(k)
                        .key("gen-regen"),
                )
                .child(
                    Button::new("用于新条目")
                        .on_press(|s: &mut State| s.gen_use_in_editor())
                        .build(k)
                        .key("gen-use"),
                ),
        )
        .child(line(advice, t))
        .child(line(s.status.as_str(), t));

    page_frame(s, body.scroll(ScrollSpec::default()), t, k)
}
pub fn settings_page(s: &State, t: Theme, k: &Kit) -> El {
    let mut body = col()
        .w_full()
        .h_full()
        .padding(20.0)
        .gap(10.0)
        .fill(t.card)
        .child(section("设置", t))
        .child(line(s.status.as_str(), t))
        .child(line("修改主密码", t))
        .child(Field::new().label("当前主密码").control(
            TextInput::new(&s.old_pw).secure().on_edit(|s: &mut State| &mut s.old_pw).build(k),
        ).build(k))
        .child(Field::new().label("新主密码").control(
            TextInput::new(&s.new_pw).secure().on_edit(|s: &mut State| &mut s.new_pw).build(k),
        ).build(k))
        .child(
            Button::new("修改主密码")
                .on_press(|s: &mut State| s.change_password())
                .build(k),
        )
        .child(line("防护", t))
        .child(
            Button::new(if s.protection { "暴力破解防护：已启用（点击关闭）" } else { "暴力破解防护：已关闭（点击启用）" })
                .on_press(|s: &mut State| { let v = !s.protection; s.set_protection(v); })
                .build(k),
        )
        .child(line("离开窗口时自动锁定", t))
        .child(
            Button::new(if s.lock_on_blur { "失焦锁定：已开启（点击关闭）" } else { "失焦锁定：已关闭（点击开启）" })
                .on_press(|s: &mut State| { let v = !s.lock_on_blur; s.set_lock_on_blur(v); })
                .build(k)
                .key("set-lock-blur"),
        )
        .child(line("公共电脑建议开启；锁定后需要重新输入主密码。", t))
        .child(line("快捷键", t))
        .child(line(
            "Ctrl+K 命令面板 · Ctrl+F 搜索 · Ctrl+N 新建 · Ctrl+L 锁定",
            t,
        ))
        .child(line("云同步（坚果云 / Gitee）", t))
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new(if s.sync_form.provider == 0 { "坚果云 ✓" } else { "坚果云" })
                        .on_press(|s: &mut State| s.sync_form.provider = 0)
                        .build(k),
                )
                .child(
                    Button::new(if s.sync_form.provider == 1 { "Gitee ✓" } else { "Gitee" })
                        .on_press(|s: &mut State| s.sync_form.provider = 1)
                        .build(k),
                ),
        );
    if s.sync_form.provider == 0 {
        body = body
            .child(text_field("坚果云用户名", &s.sync_form.a, |s| &mut s.sync_form.a, k))
            .child(text_field("应用密码", &s.sync_form.b, |s| &mut s.sync_form.b, k))
            .child(text_field("远程目录", &s.sync_form.c, |s| &mut s.sync_form.c, k));
    } else {
        body = body
            .child(text_field("Gitee Token", &s.sync_form.a, |s| &mut s.sync_form.a, k))
            .child(text_field("Owner", &s.sync_form.b, |s| &mut s.sync_form.b, k))
            .child(text_field("仓库名", &s.sync_form.c, |s| &mut s.sync_form.c, k))
            .child(text_field("分支", &s.sync_form.d, |s| &mut s.sync_form.d, k));
    }
    body = body
        .child(
            row()
                .gap(8.0)
                .child(Button::new("测试连接").on_press(|s: &mut State| s.test_sync()).build(k))
                .child(Button::new("立即同步").on_press(|s: &mut State| s.sync_run()).build(k)),
        )
        .child(line("关闭按钮行为", t))
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("最小化到托盘")
                        .on_press(|s: &mut State| s.set_close_mode(0))
                        .build(k),
                )
                .child(
                    Button::new("直接退出")
                        .on_press(|s: &mut State| s.set_close_mode(1))
                        .build(k),
                )
                .child(
                    Button::new("每次询问")
                        .on_press(|s: &mut State| s.set_close_mode(2))
                        .build(k),
                ),
        )
        .child(line("诊断", t))
        .child(
            Button::new("刷新诊断")
                .on_press(|s: &mut State| s.load_diagnostics())
                .build(k),
        )
        .child(line(s.diagnostics.as_str(), t))
        .child(line(
            &format!(
                "新主密码强度：{}",
                crate::state::password_strength(&s.new_pw.text)
            ),
            t,
        ))
        .child(line("Native Messaging Host（浏览器扩展）", t))
        .child(Field::new().label("扩展 ID（逗号分隔）").control(
            TextInput::new(&s.ext_id_edit).on_edit(|s: &mut State| &mut s.ext_id_edit).build(k),
        ).build(k))
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("注册 NM Host")
                        .on_press(|s: &mut State| s.register_nm_host())
                        .build(k),
                )
                .child(line(s.nm_status.as_str(), t)),
        )
        .child(line("危险操作", t));
    if s.confirm_reset {
        body = body
            .child(line("确认删除本地密码库？此操作不可恢复。", t))
            .child(
                row()
                    .gap(8.0)
                    .child(
                        Button::new("确认删除")
                            .on_press(|s: &mut State| s.reset_vault())
                            .build(k)
                            .key("reset-confirm"),
                    )
                    .child(
                        Button::new("取消")
                            .on_press(|s: &mut State| s.confirm_reset = false)
                            .build(k)
                            .key("reset-cancel"),
                    ),
            );
    } else {
        body = body.child(
            Button::new("重置密码库（删除本地数据）")
                .on_press(|s: &mut State| s.request_reset())
                .build(k)
                .key("reset-request"),
        );
    }
    page_frame(s, body.scroll(ScrollSpec::default()), t, k)
}

pub fn types_page(s: &State, t: Theme, k: &Kit) -> El {
    let mut body = col()
        .w_full()
        .h_full()
        .padding(20.0)
        .gap(8.0)
        .fill(t.card)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(section("自定义类型", t).grow(1.0))
                .child(
                    Button::new("刷新")
                        .on_press(|s: &mut State| s.load_types())
                        .build(k),
                )
                .child(
                    Button::new("新建类型")
                        .on_press(|s: &mut State| s.start_type_edit(None))
                        .build(k),
                ),
        )
        .child(line(s.status.as_str(), t));

    if let Some(edit) = &s.type_edit {
        let mut form = col().gap(8.0);
        form = form.child(text_field(
            "类型名",
            &edit.name,
            |s| &mut s.type_edit.as_mut().expect("type").name,
            k,
        ));
        for (i, f) in edit.fields.iter().enumerate() {
            form = form.child(
                row()
                    .gap(6.0)
                    .center_y()
                    .child(
                        TextInput::new(&f.key)
                            .width(Some(130.0))
                            .placeholder("key")
                            .on_edit(move |s: &mut State| {
                                &mut s.type_edit.as_mut().expect("type").fields[i].key
                            })
                            .build(k),
                    )
                    .child(
                        TextInput::new(&f.label)
                            .width(Some(130.0))
                            .placeholder("标签")
                            .on_edit(move |s: &mut State| {
                                &mut s.type_edit.as_mut().expect("type").fields[i].label
                            })
                            .build(k),
                    )
                    .child(
                        Button::new(f.ty.as_str())
                            .on_press(move |s: &mut State| s.cycle_field_type(i))
                            .build(k),
                    )
                    .child(
                        Button::new(if f.required { "必填 ✓" } else { "选填" })
                            .on_press(move |s: &mut State| s.toggle_field_required(i))
                            .build(k),
                    )
                    .child(
                        Button::new(if f.display == "protected" { "脱敏" } else { "明文" })
                            .on_press(move |s: &mut State| s.toggle_field_display(i))
                            .build(k),
                    )
                    .child(
                        Button::new("删除字段")
                            .on_press(move |s: &mut State| s.remove_type_field(i))
                            .build(k),
                    ),
            );
        }
        form = form.child(
            row()
                .gap(8.0)
                .child(
                    Button::new("添加字段")
                        .on_press(|s: &mut State| s.add_type_field())
                        .build(k),
                )
                .child(
                    Button::new("保存")
                        .on_press(|s: &mut State| s.save_type())
                        .build(k),
                )
                .child(
                    Button::new("取消")
                        .on_press(|s: &mut State| s.type_edit = None)
                        .build(k),
                ),
        );
        return page_frame(s, body.child(form).scroll(ScrollSpec::default()), t, k);
    }

    if s.types.is_empty() {
        body = body.child(line("点击「刷新」加载类型", t));
    }
    for ct in &s.types {
        let id = ct.custom_type.id.clone();
        let edit_ct = ct.custom_type.clone();
        let mut row_el = row()
            .h(44.0)
            .px(12.0)
            .gap(12.0)
            .center_y()
            .radius(8.0)
            .fill(t.control_off)
            .child(el().size(26.0, 26.0).radius(7.0).fill(tok::accent(0, false)))
            .child(
                col()
                    .grow(1.0)
                    .gap(2.0)
                    .child(text(ct.custom_type.name.as_str()).font(type_::BODY).color(t.text))
                    .child(line(
                        &format!(
                            "{} 个条目 · {} 个字段",
                            ct.item_count,
                            ct.custom_type.field_defs.len()
                        ),
                        t,
                    )),
            )
            .child(
                Button::new("编辑")
                    .on_press(move |s: &mut State| s.start_type_edit(Some(edit_ct.clone())))
                    .build(k),
            );
        if !ct.custom_type.builtin {
            row_el = row_el.child(
                Button::new("删除")
                    .on_press(move |s: &mut State| s.delete_type(id.clone()))
                    .build(k),
            );
        }
        body = body.child(row_el);
    }
    page_frame(s, body.scroll(ScrollSpec::default()), t, k)
}

pub fn restore_page(s: &State, t: Theme, k: &Kit) -> El {
    let mut body = col()
        .w_full()
        .h_full()
        .padding(20.0)
        .gap(10.0)
        .fill(t.card)
        .child(section("从云端恢复", t))
        .child(line("先输入主密码，再填写云端配置；恢复会覆盖本地空库", t))
        .child(line(s.status.as_str(), t))
        .child(Field::new().label("主密码").control(
            TextInput::new(&s.password_edit).secure().on_edit(|s: &mut State| &mut s.password_edit).build(k),
        ).build(k))
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new(if s.sync_form.provider == 0 { "坚果云 ✓" } else { "坚果云" })
                        .on_press(|s: &mut State| s.sync_form.provider = 0)
                        .build(k),
                )
                .child(
                    Button::new(if s.sync_form.provider == 1 { "Gitee ✓" } else { "Gitee" })
                        .on_press(|s: &mut State| s.sync_form.provider = 1)
                        .build(k),
                ),
        );
    if s.sync_form.provider == 0 {
        body = body
            .child(text_field("坚果云用户名", &s.sync_form.a, |s| &mut s.sync_form.a, k))
            .child(text_field("应用密码", &s.sync_form.b, |s| &mut s.sync_form.b, k))
            .child(text_field("远程目录", &s.sync_form.c, |s| &mut s.sync_form.c, k));
    } else {
        body = body
            .child(text_field("Gitee Token", &s.sync_form.a, |s| &mut s.sync_form.a, k))
            .child(text_field("Owner", &s.sync_form.b, |s| &mut s.sync_form.b, k))
            .child(text_field("仓库名", &s.sync_form.c, |s| &mut s.sync_form.c, k))
            .child(text_field("分支", &s.sync_form.d, |s| &mut s.sync_form.d, k));
    }
    body = body
        .child(
            Button::new("开始恢复")
                .on_press(|s: &mut State| s.restore())
                .build(k),
        )
        .child(
            Button::new("返回")
                .on_press(|s: &mut State| s.page = crate::state::Page::List)
                .build(k),
        );
    page_frame(s, body, t, k)
}
