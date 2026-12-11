//! 开发辅助 CLI：给 CI 冒烟造数据用，不属于产品功能。
//!
//! 用法：
//!   devtool init <主密码>                   创建 vault 并打印恢复助记词
//!   devtool add  <主密码> <标题> [用户名] [备注] [网址]   解锁并新增一条登录条目
//!   devtool seed-favicon <host> <png>      把图标写进 vault 同级的 favicons 缓存
//!
//! vault 路径解析与主程序一致（`PASSWD_DATA_DIR` → 系统数据目录 → `.data`）。

#![forbid(unsafe_code)]

use std::path::PathBuf;

use passwd_core::storage::item_repo::Item;
use passwd_core::vault::{self, LockedVault};

// 与主程序共用同一份 favicon 抓取/解码实现（CI 联网验证用）。
#[path = "../favicon.rs"]
mod favicon;

fn resolve_vault_path() -> PathBuf {
    if let Ok(dir) = std::env::var("PASSWD_DATA_DIR") {
        return PathBuf::from(dir).join("vault.db");
    }
    match dirs::data_dir() {
        Some(d) => d.join("passwd").join("vault.db"),
        None => PathBuf::from(".data").join("vault.db"),
    }
}

fn fail(what: &str, e: impl std::fmt::Display) -> ! {
    eprintln!("{what}: {e}");
    std::process::exit(1);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = resolve_vault_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    match args.get(1).map(String::as_str) {
        Some("init") => {
            let Some(password) = args.get(2) else {
                eprintln!("用法: devtool init <主密码>");
                std::process::exit(2);
            };
            match vault::create_vault(&path, password) {
                Ok(created) => println!("mnemonic: {}", created.mnemonic),
                Err(e) => fail("创建失败", e),
            }
        }
        Some("add") => {
            let (Some(password), Some(title)) = (args.get(2), args.get(3)) else {
                eprintln!("用法: devtool add <主密码> <标题> [用户名]");
                std::process::exit(2);
            };
            let username = args.get(4).cloned();
            let notes = args
                .get(5)
                .map(|s| s.replace("\\n", "\n"))
                .filter(|s| !s.is_empty());
            let url = args.get(6).cloned();
            let locked = match LockedVault::open(&path) {
                Ok(locked) => locked,
                Err(e) => fail("打开失败", e),
            };
            let vault = match locked.unlock_with_password(password) {
                Ok(vault) => vault,
                Err(e) => fail("解锁失败", e),
            };
            let item = Item {
                id: String::new(),
                title: title.clone(),
                url,
                username,
                password: None,
                notes,
                totp_secret: None,
                custom_fields: None,
                category_id: Some("login".to_string()),
                type_id: None,
                folder_id: None,
                tags: None,
                icon: None,
                favorite: false,
                created_at: 0,
                updated_at: 0,
            };
            match vault.add_item(item) {
                Ok(id) => println!("added: {id}"),
                Err(e) => fail("新增失败", e),
            }
        }
        Some("fetch-favicon") => {
            let Some(host) = args.get(2) else {
                eprintln!("用法: devtool fetch-favicon <host>");
                std::process::exit(2);
            };
            let bytes = match favicon::fetch(host) {
                Some(bytes) => bytes,
                None => fail("抓取 favicon 失败", host),
            };
            let dir = path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .join("favicons");
            if let Err(e) = std::fs::create_dir_all(&dir) {
                fail("创建 favicon 缓存目录失败", e);
            }
            let target = dir.join(format!("{host}.bin"));
            if let Err(e) = std::fs::write(&target, &bytes) {
                fail("写入 favicon 缓存失败", e);
            }
            println!(
                "fetched: {host} {} bytes (decoded={}) -> {}",
                bytes.len(),
                favicon::decode(&bytes).map(|(w, h, _)| format!("{w}x{h}")).unwrap_or_else(|| "no".into()),
                target.display()
            );
        }
        Some("set-close") => {
            let Some(mode) = args.get(2) else {
                eprintln!("用法: devtool set-close tray|exit|ask");
                std::process::exit(2);
            };
            if !matches!(mode.as_str(), "tray" | "exit" | "ask") {
                fail("关闭行为只能是 tray/exit/ask", mode);
            }
            let file = path.with_file_name("close_behavior.txt");
            if let Err(e) = std::fs::write(&file, mode) {
                fail("写入关闭行为失败", e);
            }
            println!("close behavior: {mode} -> {}", file.display());
        }
        Some("order") | Some("titles") => {
            let Some(password) = args.get(2) else {
                eprintln!("用法: devtool order|titles <主密码>");
                std::process::exit(2);
            };
            let vault = match LockedVault::open(&path)
                .and_then(|l| l.unlock_with_password(password))
            {
                Ok(v) => v,
                Err(e) => fail("解锁失败", e),
            };
            let names: Vec<String> = if args[1] == "order" {
                vault
                    .list_categories()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|c| !c.is_system)
                    .map(|c| c.name)
                    .collect()
            } else {
                vault
                    .list_items()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|i| i.title)
                    .collect()
            };
            println!("{}", names.join("|"));
        }
        Some("write-interaction") => {
            let (Some(password), Some(out), Some(mode)) =
                (args.get(2), args.get(3), args.get(4))
            else {
                eprintln!("用法: devtool write-interaction <主密码> <out.json> <drag|menu|edit|delete|ask|ask-cancel>");
                std::process::exit(2);
            };
            use serde_json::json;
            let mut events: Vec<serde_json::Value> = Vec::new();
            let vault = match LockedVault::open(&path)
                .and_then(|l| l.unlock_with_password(password))
            {
                Ok(v) => v,
                Err(e) => fail("解锁失败", e),
            };
            let pick_item = || {
                vault
                    .list_items()
                    .unwrap_or_default()
                    .into_iter()
                    .find(|i| i.title.contains("Markdown Demo"))
            };
            match mode.as_str() {
                "drag" => {
                    for name in ["Alpha", "Beta", "Gamma"] {
                        let exists = vault
                            .list_categories()
                            .unwrap_or_default()
                            .iter()
                            .any(|c| c.name == name);
                        if !exists {
                            if let Err(e) = vault.create_category(name, None, None, false) {
                                fail("创建测试分类失败", e);
                            }
                        }
                    }
                    let cats: Vec<_> = vault
                        .list_categories()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|c| !c.is_system)
                        .collect();
                    let (Some(first), Some(last)) = (cats.first(), cats.last()) else {
                        fail("测试分类不足", "需要至少两个自定义分类");
                    };
                    // 从第一个自定义分类拖到最后一个：至少换一位，重启后仍应保持。
                    events.push(json!({
                        "t": 0.4,
                        "type": "drag",
                        "key": format!("cat-{}", first.id),
                        "to": format!("cat-{}", last.id),
                        "dur": 0.45
                    }));
                }
                "menu" | "edit" | "delete" => {
                    let Some(item) = pick_item() else {
                        fail("没有可右键的条目", "Markdown Demo");
                    };
                    let key = format!("item-{}", item.id);
                    events.push(json!({"t":0.3,"type":"secondary-click","key":key}));
                    // rune-kit 菜单行的稳定 key：{"查看详情","编辑",分隔,"删除"}。
                    let row = match mode.as_str() {
                        "edit" => Some("item-menu-item1"),
                        "delete" => Some("item-menu-item3"),
                        _ => None,
                    };
                    if let Some(row) = row {
                        events.push(json!({"t":0.9,"type":"click","key":row}));
                    }
                }
                "ask" => events.push(json!({"t":0.4,"close_request":true})),
                "ask-cancel" => {
                    events.push(json!({"t":0.3,"close_request":true}));
                    events.push(json!({"t":1.0,"type":"click","key":"close-cancel"}));
                }
                other => fail("未知交互脚本模式", other),
            }
            if let Some(parent) = std::path::Path::new(out).parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let text = serde_json::to_string_pretty(&events).unwrap_or_default();
            if let Err(e) = std::fs::write(out, text) {
                fail("写入脚本失败", e);
            }
            println!("wrote: {out} ({} events)", events.len());
        }
        Some("seed-favicon") => {
            let (Some(host), Some(file)) = (args.get(2), args.get(3)) else {
                eprintln!("用法: devtool seed-favicon <host> <png路径>");
                std::process::exit(2);
            };
            let bytes = match std::fs::read(file) {
                Ok(bytes) => bytes,
                Err(e) => fail("读取图标失败", e),
            };
            let dir = path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .join("favicons");
            if let Err(e) = std::fs::create_dir_all(&dir) {
                fail("创建 favicon 缓存目录失败", e);
            }
            let target = dir.join(format!("{host}.bin"));
            if let Err(e) = std::fs::write(&target, &bytes) {
                fail("写入 favicon 缓存失败", e);
            }
            println!("seeded: {} ({} bytes)", target.display(), bytes.len());
        }
        Some("add-typed") => {
            let (Some(password), Some(title), Some(type_id)) =
                (args.get(2), args.get(3), args.get(4))
            else {
                eprintln!("用法: devtool add-typed <主密码> <标题> <类型ID> [k=v;k=v]");
                std::process::exit(2);
            };
            let pairs = args.get(5).cloned().unwrap_or_default();
            let locked = match LockedVault::open(&path) {
                Ok(locked) => locked,
                Err(e) => fail("打开失败", e),
            };
            let vault = match locked.unlock_with_password(password) {
                Ok(vault) => vault,
                Err(e) => fail("解锁失败", e),
            };
            let mut map = serde_json::Map::new();
            for pair in pairs.split(';') {
                if let Some((k, v)) = pair.split_once('=') {
                    let (k, v) = (k.trim(), v.trim());
                    if !k.is_empty() && !v.is_empty() {
                        map.insert(k.to_string(), serde_json::Value::String(v.to_string()));
                    }
                }
            }
            let api_key = map
                .get("api_key")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let category = match type_id.as_str() {
                "api_token" => "api_token",
                "login" => "login",
                _ => "custom",
            };
            let item = Item {
                id: String::new(),
                title: title.clone(),
                url: map
                    .get("base_url")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                username: None,
                password: api_key,
                notes: None,
                totp_secret: None,
                custom_fields: if map.is_empty() {
                    None
                } else {
                    Some(serde_json::Value::Object(map))
                },
                category_id: Some(category.to_string()),
                type_id: Some(type_id.clone()),
                folder_id: None,
                tags: None,
                icon: None,
                favorite: false,
                created_at: 0,
                updated_at: 0,
            };
            match vault.add_item(item) {
                Ok(id) => println!("added: {id}"),
                Err(e) => fail("新增失败", e),
            }
        }
        _ => {
            eprintln!("用法: devtool init <主密码> | devtool add <主密码> <标题> [用户名] | devtool add-typed <主密码> <标题> <类型ID> [k=v;k=v]");
            std::process::exit(2);
        }
    }
}
