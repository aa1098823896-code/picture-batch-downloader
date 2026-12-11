use std::{cell::{Cell, RefCell}, rc::Rc};
use url::Url;
use wasm_bindgen_futures::spawn_local;

use crate::browser::{BResult, J, chrome, document, error, gallery::query, global, message, obj, send_request, translate};

const GUIDE: &str = r#"Help me configure the installed Picture Batch Downloader extension using its Local Website Rules settings.
Inspect the indicated webpage in my browser. Use the extension's existing capture, classification and naming features first. This task should only require a short local JSON rule. Keep source code and installation files untouched. If the rule fields cannot express what I need, tell me which general feature is missing before proposing a rebuild.

Create one JSON object. Set origin to the exact scheme, host and port. Optionally set path to a path prefix beginning with / (default /). Set at least one of main, sku or detail to a CSS selector matching an image or its container on the page. Set image_attr only if a data- attribute on the matched elements holds the preferred image URL. For a product ID use id: "query:parameterName" or id: "path" (last non-empty path segment). An optional filename uses {name}, {index}, {category}, {title}, {id}, {label}, {date} and {ext}. Use id when the filename contains {id}. Use only fields supported by this format.

In Settings, open Local website rules (网站专用规则) and expand Try and enable AI rule (试跑和启用 AI 规则). Select the webpage, put the JSON in AI-generated rule, then click Try rule (试跑规则). Check the displayed image counts and filename examples. Fix the draft and retry if needed. Once the trial matches the request, click Enable rule (启用规则) and verify that it appears in the enabled rules list. The rule stays in this browser profile.
If you cannot operate the browser, return the JSON and the exact steps for trying and enabling it. Reply in my language."#;

type Trial = (f64, String);

struct Panel {
    root: J,
    tabs: RefCell<Vec<J>>,
    last_trial: RefCell<Option<Trial>>,
    busy: Cell<bool>,
}

impl Panel {
    fn node(&self, selector: &str) -> J { query(&self.root, selector) }

    fn status(&self, text: &str) {
        self.node("#site-rule-status").set("textContent", translate(text));
    }

    fn selection(&self) -> Option<Trial> {
        let id = self.node("#site-rule-tab").get("value").string().parse::<f64>().ok()?;
        self.tabs.borrow().iter().any(|tab| tab.get("id").num() == id)
            .then(|| (id, self.node("#site-rule-draft").get("value").string()))
    }

    fn sync_controls(&self) {
        let trial = self.selection();
        let matched = trial.is_some() && trial == *self.last_trial.borrow();
        let busy = self.busy.get();
        self.node("[data-site-rule=enable]").set("disabled", busy || !matched);
        self.node("[data-site-rule=preview]").set("disabled", busy || trial.as_ref().is_none_or(|(_, text)| text.trim().is_empty()));
        self.node("[data-site-rule=handoff]").set("disabled", busy || trial.is_none());
        self.node("[data-site-rule=refresh]").set("disabled", busy);
        self.node("#site-rule-tab").set("disabled", busy);
        self.node("#site-rule-draft").set("readOnly", busy);
    }

    fn invalidate(&self) {
        self.last_trial.borrow_mut().take();
        self.node("#site-rule-preview").m("replaceChildren", &[]);
        self.status("");
        self.sync_controls();
    }

    async fn rule_request(&self, operation: &str, tab: f64, draft: &str) -> BResult<J> {
        send_request(obj(&[("type", "standalone:site-rules".into()), ("operation", operation.into()),
            ("tab_id", tab.into()), ("draft", draft.into())])).await
    }

    async fn refresh_tabs(&self) -> BResult<()> {
        let select = self.node("#site-rule-tab");
        let previous = select.get("value").string();
        let tabs = chrome().get("tabs").call("query", &[obj(&[("currentWindow", true.into())])])?.wait().await?;
        let mut listed = Vec::new();
        let mut options = Vec::new();
        for tab in tabs.items() {
            let Ok(url) = Url::parse(&tab.get("url").string()) else { continue; };
            if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
                continue;
            }
            let title = tab.get("title").string();
            let option = document().m("createElement", &["option".into()]);
            option.set("value", tab.get("id").num().to_string());
            option.set("textContent", if title.is_empty() { format!("{}{}", url.origin().ascii_serialization(), url.path()) }
                else { format!("{title} · {}", url.origin().ascii_serialization()) });
            options.push(option);
            listed.push(tab);
        }
        if options.is_empty() {
            let option = document().m("createElement", &["option".into()]);
            option.set("textContent", translate("请先打开一个网页，再刷新列表。"));
            options.push(option);
        }
        select.m("replaceChildren", &options);
        if options.iter().any(|option| option.get("value").string() == previous && !listed.is_empty()) {
            select.set("value", &previous);
        }
        *self.tabs.borrow_mut() = listed;
        self.invalidate();
        Ok(())
    }

    fn button(action: &str, label: &str, draft: &str) -> J {
        let button = document().m("createElement", &["button".into()]);
        button.set("type", "button");
        button.set("className", "button");
        button.set("textContent", translate(label));
        button.get("dataset").set("siteRule", action);
        button.get("dataset").set("draft", draft);
        button
    }

    fn show_rules(&self, rules: &J) {
        let list = self.node("#site-rule-list");
        let mut rows = Vec::new();
        for rule in rules.items() {
            let row = document().m("createElement", &["li".into()]);
            let address = document().m("createElement", &["span".into()]);
            address.set("textContent", format!("{}{}", rule.get("origin").string(), rule.get("path").string()));
            address.m("setAttribute", &["data-source-text".into(), "".into()]);
            let draft = global().get("JSON").m("stringify", &[rule, J::default(), 2.into()]).string();
            row.m("append", &[address, Self::button("edit", "编辑规则", &draft), Self::button("remove", "移除规则", &draft)]);
            rows.push(row);
        }
        if rows.is_empty() {
            let empty = document().m("createElement", &["li".into()]);
            empty.set("textContent", translate("还没有启用的网站规则。"));
            rows.push(empty);
        }
        list.m("replaceChildren", &rows);
    }

    fn show_preview(&self, result: &J) {
        let target = self.node("#site-rule-preview");
        let info = document().m("createElement", &["p".into()]);
        let counts = ["主图", "SKU", "详情", "视频"].into_iter().enumerate().map(|(index, label)| {
            let count = result.get("counts").at(index as u32).num() as usize;
            format!("{} {count}", translate(label))
        }).collect::<Vec<_>>().join(" · ");
        info.set("textContent", counts);
        let list = document().m("createElement", &["ul".into()]);
        list.m("setAttribute", &["aria-label".into(), translate("文件名示例").into()]);
        for name in result.get("filenames").items() {
            let item = document().m("createElement", &["li".into()]);
            item.set("textContent", name);
            list.m("append", &[item]);
        }
        target.m("replaceChildren", &[info, list]);
    }

    async fn action(&self, action: &str, draft: String) -> BResult<()> {
        match action {
            "refresh" => self.refresh_tabs().await?,
            "edit" => {
                self.node("#site-rule-import").set("open", true);
                let input = self.node("#site-rule-draft");
                input.set("value", draft);
                input.m("focus", &[]);
                self.invalidate();
            }
            "remove" => {
                self.show_rules(&self.rule_request("remove", 0.0, &draft).await?.get("rules"));
                self.status("已移除网站规则。");
            }
            "preview" | "enable" => {
                let (tab, draft) = self.selection().ok_or_else(|| error("请先选择试跑页面。"))?;
                if draft.trim().is_empty() { return Err(error("请先填写 AI 生成的规则。")); }
                if action == "enable" && self.last_trial.borrow().as_ref() != Some(&(tab, draft.clone())) {
                    return Err(error("请先试跑当前草稿。"));
                }
                self.last_trial.borrow_mut().take();
                self.node("#site-rule-preview").m("replaceChildren", &[]);
                self.status("正在试跑规则…");
                let result = self.rule_request(action, tab, &draft).await?;
                if action == "enable" { self.show_rules(&result.get("rules")); }
                if self.selection().as_ref() == Some(&(tab, draft.clone())) {
                    self.show_preview(&result.get("preview"));
                    if action == "preview" {
                        *self.last_trial.borrow_mut() = Some((tab, draft));
                        self.status("试跑通过。核对示例后即可启用规则。");
                    } else {
                        self.node("#site-rule-saved").set("open", true);
                        self.status("已启用网站规则，下次提取时生效。");
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn handoff(self: &Rc<Self>) {
        let Some((id, _)) = self.selection() else { return; };
        let tabs = self.tabs.borrow();
        let Some(tab) = tabs.iter().find(|tab| tab.get("id").num() == id) else { return; };
        let Ok(url) = Url::parse(&tab.get("url").string()) else { return; };
        let need = self.node("#site-rule-need").get("value").string();
        if need.trim().is_empty() {
            self.status("请先用一句话描述你的需求。");
            self.node("#site-rule-need").m("focus", &[]);
            return;
        }
        let text = format!("{GUIDE}\n\nTarget tab: {}{}\nMy request: {}", url.origin().ascii_serialization(), url.path(), need.trim());
        let clip = global().get("navigator").get("clipboard").call("writeText", &[text.as_str().into()]);
        let panel = Rc::clone(self);
        spawn_local(async move {
            let copied = match clip { Ok(write) => write.wait().await.is_ok(), Err(_) => false };
            let field = panel.node("#site-rule-prompt");
            field.set("hidden", copied);
            if copied {
                panel.status("已复制指令，把它粘贴给你的 AI。");
            } else {
                field.set("value", text);
                field.m("focus", &[]);
                field.m("select", &[]);
                panel.status("请复制已选中的指令并交给 AI。");
            }
        });
    }
}

pub(in crate::browser) fn connect(root: J) {
    let panel = Rc::new(Panel { root, tabs: RefCell::default(), last_trial: RefCell::default(), busy: Cell::new(false) });
    let reset = Rc::clone(&panel);
    panel.node("#site-rule-draft").on("input", false, move |_| reset.invalidate());
    let reset = Rc::clone(&panel);
    panel.node("#site-rule-tab").on("change", false, move |_| reset.invalidate());
    let handle = Rc::clone(&panel);
    panel.root.on("click", false, move |event| {
        let control = event.get("target").m("closest", &["[data-site-rule]".into()]);
        if control.none() || handle.busy.get() { return; }
        let action = control.get("dataset").get("siteRule").string();
        if action == "handoff" { handle.handoff(); return; }
        handle.busy.set(true);
        handle.sync_controls();
        let task = Rc::clone(&handle);
        spawn_local(async move {
            if let Err(problem) = task.action(&action, control.get("dataset").get("draft").string()).await {
                task.status(&message(&problem));
            }
            task.busy.set(false);
            task.sync_controls();
        });
    });
    spawn_local(async move {
        if let Err(problem) = panel.refresh_tabs().await { panel.status(&message(&problem)); }
        match panel.rule_request("list", 0.0, "").await {
            Ok(result) => panel.show_rules(&result.get("rules")),
            Err(problem) => panel.status(&message(&problem)),
        }
    });
}
