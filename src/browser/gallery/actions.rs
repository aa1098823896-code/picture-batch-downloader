use std::rc::Rc;

use futures_util::{StreamExt, stream};
use js_sys::{Object, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use crate::download::{Archive, Crc32};

use super::super::transfer::{construct, plan_downloads, save_blob, save_entry, source_blob};
use super::{
    BResult, Gallery, J, chrome, error, global, is_id, list,
    message, obj, or_text, request, translate, translate_bindings,
};

async fn read_member(entry: &J) -> BResult<(J, usize, u32)> {
    let blob = source_blob(entry.clone()).await?;
    let length = blob.get("size").num() as usize;
    if length > crate::MAX_MEMBER {
        return Err(error("单个素材超过 ZIP 文件大小上限"));
    }
    const CHUNK: usize = 4 * 1024 * 1024;
    let mut crc = Crc32::new();
    for start in (0..length).step_by(CHUNK) {
        let chunk = if length <= CHUNK { blob.clone() }
            else { blob.call("slice", &[(start as u32).into(), ((start + CHUNK).min(length) as u32).into()])? };
        let bytes = chunk.call("arrayBuffer", &[])?.wait().await?;
        crc.update(&Uint8Array::new(&bytes.0).to_vec());
    }
    Ok((blob, length, crc.finish()))
}

fn blob(parts: impl IntoIterator<Item = J>, media_type: &str) -> BResult<J> {
    construct("Blob", [list(parts), obj(&[("type", media_type.into())])])
}

impl Gallery {
    async fn archive(
        &self, entries: &[J], name: String, failures: &mut Vec<JsValue>, accepted: &mut u32,
    ) -> BResult<J> {
        let mut archive = Archive::new();
        let mut parts = Vec::with_capacity(entries.len() * 2 + 1);
        let mut members = std::pin::pin!(
            stream::iter(entries.iter().map(|entry| async move { (entry, read_member(entry).await) })).buffered(4)
        );
        while let Some((entry, result)) = members.next().await {
            let (contents, length, crc) = match result {
                Ok(member) => member,
                Err(failure) => {
                    failures.push(failure);
                    continue;
                }
            };
            let filename = entry.get("filename").string();
            match archive.member_header(&filename, length, crc) {
                Ok(header) => {
                    parts.push(J(Uint8Array::from(header.as_slice()).into()));
                    parts.push(contents);
                    *accepted += 1;
                }
                Err(_) => failures.push(error(format!("无法加入 ZIP 文件 {filename}"))),
            }
        }
        if *accepted != 0 {
            let directory = archive.finish().map_err(error)?;
            parts.push(J(Uint8Array::from(directory.as_slice()).into()));
            let download = save_blob(blob(parts, "application/zip")?, &name, false).await?;
            self.state.borrow_mut().last_download = download;
        }
        Ok(J::default())
    }

    async fn download(self: Rc<Self>, effect: J) -> BResult<J> {
        let mode = or_text(effect.get("mode"), "files");
        let settings = self.state.borrow().settings.clone();
        let resize = effect.get("resize_width");
        let settings = if resize.truthy() {
            let new = obj(&[]);
            Object::<JsValue>::assign(new.0.unchecked_ref(), settings.0.unchecked_ref());
            new.set("target_width", resize);
            new.set("target_height", 0);
            new
        } else { settings };
        let assets = effect.get("assets");
        let output = plan_downloads(if assets.none() { list([]) } else { assets }, settings, &mode,
            or_text(effect.get("title"), "图片批量下载").into())?;
        let entries = output.get("entries").items();
        if entries.is_empty() {
            self.notice("没有可下载的素材");
            return Ok(J::default());
        }
        if mode == "zip" && self.state.borrow().busy_zip {
            self.notice("上一份压缩包正在准备");
            return Ok(J::default());
        }
        self.notice(&translate_bindings("正在准备 {count} 项素材…", &obj(&[("count", (entries.len() as u32).into())])));
        let mut failures = Vec::new();
        let mut accepted = 0;
        if mode == "zip" {
            self.state.borrow_mut().busy_zip = true;
            let result = self.archive(&entries, output.get("archive_name").string(), &mut failures, &mut accepted).await;
            self.state.borrow_mut().busy_zip = false;
            result?;
        } else {
            for entry in entries {
                match save_entry(entry, matches!(mode.as_str(), "save_as" | "save-as")).await {
                    Ok(download) => {
                        self.state.borrow_mut().last_download = download;
                        accepted += 1;
                    }
                    Err(failure) => failures.push(failure),
                }
            }
        }
        let mut status = translate_bindings("已交给浏览器保存 {count} 项。", &obj(&[("count", accepted.into())]));
        if let Some(first) = failures.first() {
            status.push(' ');
            status.push_str(&translate_bindings("有 {count} 项失败。首个原因：{message}", &obj(&[
                ("count", (failures.len() as u32).into()), ("message", translate(&message(first)).into()),
            ])));
        }
        self.notice(&status);
        Ok(J::default())
    }

    pub(super) async fn close_settings(self: Rc<Self>) -> BResult<J> {
        let pending = self.state.borrow().latest_settings_write.clone();
        if !pending.none() {
            pending.wait().await?;
        }
        if !self.embedded_settings.none() {
            self.embedded_settings.call("close", &[])
        } else {
            request(obj(&[("type", "standalone:return-from-settings".into())])).await
        }
    }

    pub(super) fn perform(self: &Rc<Self>, effect: J) -> BResult<()> {
        match effect.get("type").string().as_str() {
            "download" => self.detached(Rc::clone(self).download(effect)),
            "scan" | "gallery" => {
                let open = effect.get("type").string() == "gallery" || effect.get("open").0.as_bool() == Some(true);
                self.detached(Rc::clone(self).scan(or_text(effect.get("scope"), "page"), open, effect.get("tab_id")));
            }
            "side_panel" => {
                let id = self.state.borrow().window_id.clone();
                if !is_id(&id) {
                    return Err(error("当前窗口尚未就绪"));
                }
                let open = chrome().get("sidePanel").call("open", &[obj(&[("windowId", id)])])?;
                self.detached(open.wait());
            }
            "options" => {
                if let Some(dialog) = &self.settings_dialog {
                    dialog.open(Some(&effect.get("section").string()))?;
                }
            }
            "return_from_settings" => self.detached(Rc::clone(self).close_settings()),
            "clipboard" => {
                let written = global().get("navigator").get("clipboard")
                    .call("writeText", &[or_text(effect.get("text"), "").into()])?;
                let page = Rc::clone(self);
                self.detached(async move {
                    written.wait().await?;
                    page.notice("已复制链接");
                    Ok(J::default())
                });
            }
            "file" => {
                let data = blob([or_text(effect.get("text"), "").into()], "text/plain;charset=utf-8")?;
                let filename = translate(&or_text(effect.get("filename"), "图片链接.txt"));
                let page = Rc::clone(self);
                self.detached(async move {
                    let download = save_blob(data, &filename, false).await?;
                    page.state.borrow_mut().last_download = download;
                    Ok(J::default())
                });
            }
            "search_baidu" => {
                let source = url::Url::parse(&effect.get("url").string()).map_err(|_| error("图片地址无效"))?;
                if !matches!(source.scheme(), "http" | "https") || !source.username().is_empty() || source.password().is_some() {
                    return Err(error("图片地址无效"));
                }
                let mut target = url::Url::parse("https://image.baidu.com/n/pc_search").unwrap();
                target.query_pairs_mut().append_pair("queryImageUrl", source.as_str());
                let opened = chrome().get("tabs").call("create", &[obj(&[("url", target.as_str().into())])])?;
                self.detached(opened.wait());
            }
            "editor" => self.detached(request(obj(&[
                ("type", "standalone:editor".into()), ("asset", effect.get("asset")), ("title", effect.get("title")),
                ("window_id", self.state.borrow().window_id.clone()),
            ]))),
            "show_downloads" => {
                let previous = self.state.borrow().last_download.clone();
                let downloads = chrome().get("downloads");
                let shown = if previous.none() { downloads.call("showDefaultFolder", &[])? } else { downloads.call("show", &[previous])? };
                self.detached(shown.wait());
            }
            _ => {}
        }
        Ok(())
    }
}
