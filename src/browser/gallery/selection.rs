use std::collections::HashMap;

use crate::ui::{SelectionCommand, SelectionUpdate};

use super::{J, data, obj, query, query_all, translate_bindings};

pub(super) struct Selection {
    rows: Vec<(J, J)>,
    row_by_key: HashMap<String, usize>,
    groups: Vec<(J, usize)>,
    group_by_name: HashMap<String, usize>,
    all: J,
    count_label: J,
    commands: Vec<J>,
    summary: J,
    ring: J,
    ring_text: J,
    download_text: J,
    resize: J,
}

impl Selection {
    pub(super) fn new(app: &J) -> Self {
        let rows: Vec<_> = query_all(app, ".asset-card").into_iter().map(|card| {
            let input = query(&card, ".card-check");
            (card, input)
        }).collect();
        let row_by_key = rows.iter().enumerate().map(|(index, (card, _))| (data(card, "assetId").string(), index)).collect();
        let groups: Vec<_> = query_all(app, "[data-selection-group]").into_iter().map(|input| {
            let slot = data(&input, "selectionGroup").string().parse().unwrap_or(0);
            (input, slot)
        }).collect();
        let group_by_name = groups.iter().map(|(input, slot)| (data(input, "value").string(), *slot)).collect();
        let ring = query(app, ".selection-ring");
        Self {
            rows, row_by_key, groups, group_by_name,
            all: query(app, "[data-action=\"select-all\"]"),
            count_label: query(app, ".selection-count"),
            commands: query_all(app, "[data-action=\"download-selected\"],[data-action=\"zip-selected\"],[data-action=\"export-links\"],[data-action=\"copy-links\"]"),
            summary: query(app, ".asset-summary strong"),
            ring_text: ring.get("firstElementChild"),
            ring,
            download_text: query(app, ".inspector-actions [data-action=\"download-selected\"]").get("lastChild"),
            resize: query(app, "[data-action=\"open-resize\"]"),
        }
    }

    fn patch(&self, update: SelectionUpdate) {
        let SelectionUpdate { count, resizable, all, percent, groups, changes } = update;
        if changes.is_empty() {
            return;
        }
        for (index, checked) in changes {
            if let Some((card, input)) = self.rows.get(index) {
                if input.get("checked").truthy() != checked {
                    input.set("checked", checked);
                }
                card.get("classList").m("toggle", &["is-selected".into(), checked.into()]);
            }
        }
        self.all.set("checked", all);
        for (input, slot) in &self.groups {
            input.set("checked", groups.get(*slot).copied().unwrap_or(false));
        }
        self.count_label.set("textContent", translate_bindings("已选择 {selected} / 全部 {total}", &obj(&[
            ("selected", count.into()), ("total", (self.rows.len() as u32).into()),
        ])));
        for command in &self.commands {
            command.set("disabled", count == 0);
        }
        if !self.summary.none() {
            let percent_text = format!("{percent}%");
            self.summary.set("textContent", count);
            self.ring.get("style").m("setProperty", &["--percent".into(), percent_text.as_str().into()]);
            self.ring.m("setAttribute", &["aria-label".into(), translate_bindings(
                "已选择 {percent}%", &obj(&[("percent", percent.into())]),
            ).into()]);
            self.ring_text.set("textContent", percent_text);
            self.download_text.set("nodeValue", translate_bindings(
                "批量下载（{selected}）", &obj(&[("selected", count.into())]),
            ));
            self.resize.set("disabled", !resizable);
        }
    }

    pub(super) fn apply(&self, action: &J) -> bool {
        let value = action.get("value");
        let checked = action.get("checked").0.as_bool();
        let command = match action.get("name").string().as_str() {
            "select-asset" => SelectionCommand::Asset(self.row_by_key.get(&value.string()).copied()),
            "select-category" => SelectionCommand::Category(self.group_by_name.get(&value.string()).copied()),
            "select-all" => SelectionCommand::All,
            "inverse-selection" => SelectionCommand::Invert,
            "box-select" => SelectionCommand::Box(value.items().iter().filter_map(|key|
                self.row_by_key.get(&key.string()).copied()
            ).collect()),
            _ => return false,
        };
        self.patch(crate::VIEW.with_borrow_mut(|view| view.select(command, checked)));
        true
    }
}
