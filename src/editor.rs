use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use crate::download::{is_forbidden, reserved_device};

const SIZE_ERROR: &str = "尺寸超出浏览器可处理的范围";
const CROP_ERROR: &str = "裁剪区域须在图片内，且宽高至少为 1 像素";
const NAME_ERROR: &str = "保存文件名无效";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
struct Size {
    width: u32,
    height: u32,
}

impl Size {
    fn valid(self) -> bool {
        (1..=16_384).contains(&self.width)
            && (1..=16_384).contains(&self.height)
            && u64::from(self.width) * u64::from(self.height) <= 80_000_000
    }

    fn preview(self) -> Self {
        let largest = self.width.max(self.height);
        if largest <= 1_200 {
            return self;
        }
        Self {
            width: proportional(1_200, self.width, largest).max(1),
            height: proportional(1_200, self.height, largest).max(1),
        }
    }
}

fn proportional(target: u32, other: u32, base: u32) -> u32 {
    let numerator = u64::from(target) * u64::from(other);
    let denominator = u64::from(base);
    u32::try_from((numerator + denominator / 2) / denominator).unwrap_or(u32::MAX)
}

#[derive(Deserialize)]
struct Conversion {
    source_width: u32,
    source_height: u32,
    width: u32,
    height: u32,
}

pub fn converted_size(input: Value) -> Result<Value, String> {
    let Conversion { source_width, source_height, mut width, mut height } =
        serde_json::from_value(input).map_err(|error| error.to_string())?;
    let error = "转换尺寸超出浏览器画布范围";
    if source_width == 0 || source_height == 0 {
        return Err(error.into());
    }
    if width == 0 && height == 0 {
        (width, height) = (source_width, source_height);
    } else if width == 0 {
        width = proportional(height, source_width, source_height);
    } else if height == 0 {
        height = proportional(width, source_height, source_width);
    }
    let size = Size { width, height };
    if !size.valid() {
        return Err(error.into());
    }
    Ok(json!(size))
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
struct Appearance {
    brightness: u32,
    contrast: u32,
    saturation: u32,
    warmth: u32,
    blur: u32,
    filter: Filter,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Filter { None, Grayscale, Invert, Sepia }

impl Default for Appearance {
    fn default() -> Self {
        Self { brightness: 100, contrast: 100, saturation: 100, warmth: 0, blur: 0, filter: Filter::None }
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Command {
    Open { size: Size, filename: String },
    Crop { x: f64, y: f64, width: f64, height: f64 },
    Rotate { angle: f64 },
    Flip { horizontal: bool },
    Resize { size: Size },
    Tone { appearance: Appearance },
    Mark { mark: Value },
    Undo,
    Redo,
    Reset,
    Export { format: String },
}

#[derive(Serialize)]
struct Paint {
    #[serde(flatten)]
    area: Size,
    #[serde(skip_serializing_if = "Option::is_none")]
    matrix: Option<[f64; 6]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mark: Option<Value>,
}

struct Revision {
    paint: Paint,
    appearance: Appearance,
}

pub struct Editor {
    original: Size,
    filename: String,
    history: Vec<Revision>,
    cursor: usize,
}

#[derive(Clone, Copy)]
struct Crop {
    x: u32,
    y: u32,
    size: Size,
}

impl Crop {
    fn within(frame: Size, x: f64, y: f64, width: f64, height: f64) -> Option<Self> {
        // Check bounds before converting floats so invalid fields cannot saturate into valid coordinates.
        if [x, y, width, height].into_iter().any(|value| !value.is_finite() || value.fract() != 0.0)
            || x < 0.0 || y < 0.0 || width < 1.0 || height < 1.0
            || x + width > f64::from(frame.width) || y + height > f64::from(frame.height)
        {
            return None;
        }
        Some(Self { x: x as u32, y: y as u32, size: Size { width: width as u32, height: height as u32 } })
    }
}

impl Editor {
    fn size(&self) -> Size {
        self.revision().map_or(self.original, |revision| revision.paint.area)
    }

    fn revision(&self) -> Option<&Revision> {
        self.cursor.checked_sub(1).and_then(|index| self.history.get(index))
    }

    fn appearance(&self) -> Appearance {
        self.revision().map_or_else(Appearance::default, |revision| revision.appearance)
    }

    fn view(&self, append: Option<&Paint>) -> Value {
        let size = self.size();
        json!({"size":size,"preview":size.preview(),"appearance":self.appearance(),
               "active":self.cursor,"can_redo":self.cursor < self.history.len(),"append":append})
    }

    fn commit(&mut self, paint: Paint, appearance: Appearance) -> Value {
        self.history.truncate(self.cursor);
        self.history.push(Revision { paint, appearance });
        self.cursor += 1;
        self.view(self.revision().map(|revision| &revision.paint))
    }

    fn edit(&mut self, command: Command) -> Result<Value, String> {
        let mut size = self.size();
        let mut appearance = self.appearance();
        let mut mark = None;
        let matrix = match command {
            Command::Open { .. } => unreachable!(),
            Command::Undo => {
                self.cursor = self.cursor.saturating_sub(1);
                return Ok(self.view(None));
            }
            Command::Redo => {
                self.cursor = (self.cursor + 1).min(self.history.len());
                return Ok(self.view(None));
            }
            Command::Reset => {
                self.history.clear();
                self.cursor = 0;
                return Ok(self.view(None));
            }
            Command::Export { format } => {
                if !size.valid() {
                    return Err(SIZE_ERROR.into());
                }
                return Ok(json!({"filename":export_name(&self.filename, &format)?}));
            }
            Command::Crop { x, y, width, height } => {
                let crop = Crop::within(size, x, y, width, height).ok_or(CROP_ERROR)?;
                size = crop.size;
                Some([1.0, 0.0, 0.0, 1.0, -f64::from(crop.x), -f64::from(crop.y)])
            }
            Command::Rotate { angle } => {
                let (bounds, transform) = rotation(size, angle)?;
                size = bounds;
                Some(transform)
            }
            Command::Flip { horizontal } => Some(if horizontal {
                [-1.0, 0.0, 0.0, 1.0, f64::from(size.width), 0.0]
            } else {
                [1.0, 0.0, 0.0, -1.0, 0.0, f64::from(size.height)]
            }),
            Command::Resize { size: target } => {
                if !target.valid() {
                    return Err(SIZE_ERROR.into());
                }
                let rx = f64::from(target.width) / f64::from(size.width);
                let ry = f64::from(target.height) / f64::from(size.height);
                size = target;
                Some([rx, 0.0, 0.0, ry, 0.0, 0.0])
            }
            Command::Tone { appearance: changed } => {
                appearance = changed;
                None
            }
            Command::Mark { mark: added } => {
                mark = Some(added);
                None
            }
        };
        Ok(self.commit(Paint { area: size, matrix, mark }, appearance))
    }

    pub fn geometry(&self, operation: u32, a: f64, b: f64, c: f64, d: f64) -> Option<[f64; 4]> {
        let size = self.size();
        let (width, height) = (f64::from(size.width), f64::from(size.height));
        match operation {
            0 => {
                let crop = Crop::within(size, a, b, c, d)?;
                (crop.size != size).then_some([a * 100.0 / width, b * 100.0 / height,
                    c * 100.0 / width, d * 100.0 / height])
            }
            1 if c > 0.0 && d > 0.0 => Some([(a * width / c).clamp(0.0, width),
                (b * height / d).clamp(0.0, height), 0.0, 0.0]),
            2 if [a, b, c, d].into_iter().all(f64::is_finite) => {
                let (a, c) = (a.clamp(0.0, width), c.clamp(0.0, width));
                let (b, d) = (b.clamp(0.0, height), d.clamp(0.0, height));
                let x = a.min(c).floor().min(width - 1.0);
                let y = b.min(d).floor().min(height - 1.0);
                Some([x, y, (a.max(c).ceil() - x).max(1.0), (b.max(d).ceil() - y).max(1.0)])
            }
            3 if a.is_finite() && a.fract() == 0.0 && (1.0..=16_384.0).contains(&a) => {
                let (from, to) = if b == 0.0 { (size.width, size.height) } else { (size.height, size.width) };
                Some([f64::from(proportional(a as u32, to, from).max(1)), 0.0, 0.0, 0.0])
            }
            _ => None,
        }
    }
}

pub fn request(session: &mut Option<Editor>, input: Value) -> Result<Value, String> {
    let command = serde_json::from_value(input).map_err(|error| error.to_string())?;
    if let Command::Open { size, filename } = command {
        if size.width == 0 || size.height == 0 {
            return Err(SIZE_ERROR.into());
        }
        let editor = Editor { original: size, filename, history: Vec::new(), cursor: 0 };
        let view = editor.view(None);
        *session = Some(editor);
        return Ok(view);
    }
    session.as_mut().ok_or("请从素材预览打开图片编辑器")?.edit(command)
}

fn rotation(size: Size, angle: f64) -> Result<(Size, [f64; 6]), &'static str> {
    if !angle.is_finite() || angle.abs() > 180.0 {
        return Err("旋转角度须在 -180° 至 180° 之间");
    }
    let (cos, sin) = if angle % 90.0 == 0.0 {
        [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)]
            [((angle / 90.0) as i32).rem_euclid(4) as usize]
    } else {
        let (sin, cos) = (angle * std::f64::consts::PI / 180.0).sin_cos();
        (cos, sin)
    };
    let (w, h) = (f64::from(size.width), f64::from(size.height));
    let width = ((w * cos).abs() + (h * sin).abs() - 1e-9).ceil();
    let height = ((w * sin).abs() + (h * cos).abs() - 1e-9).ceil();
    let bounds = Size { width: width as u32, height: height as u32 };
    if !bounds.valid() {
        return Err(SIZE_ERROR);
    }
    Ok((bounds, [cos, sin, -sin, cos, (width - w * cos + h * sin) / 2.0,
        (height - w * sin - h * cos) / 2.0]))
}

fn export_name(filename: &str, format: &str) -> Result<String, &'static str> {
    let extension = match format {
        "jpeg" => "jpg",
        "png" => "png",
        "webp" => "webp",
        _ => return Err(NAME_ERROR),
    };
    for part in filename.split('/') {
        if part.is_empty() || part.ends_with(['.', ' ']) ||
            part.chars().any(is_forbidden) || reserved_device(part)
        {
            return Err(NAME_ERROR);
        }
    }
    let leaf = filename.rsplit('/').next().unwrap();
    let end = leaf.rfind('.').filter(|index| *index > 0).map_or(filename.len(), |index| filename.len() - leaf.len() + index);
    Ok(format!("{}.{extension}", &filename[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open() -> Option<Editor> {
        let mut editor = None;
        request(&mut editor, json!({"action":"open","size":{"width":160,"height":90},
            "filename":"商品详情/主图_01_100000000002_20261210-120000.jpg"})).unwrap();
        editor
    }

    #[test]
    fn history_keeps_bounds_and_new_edits_discard_redo() {
        let mut editor = open();
        let crop = request(&mut editor, json!({"action":"crop","x":20,"y":10,"width":80,"height":40})).unwrap();
        assert_eq!(crop["append"]["matrix"], json!([1.0, 0.0, 0.0, 1.0, -20.0, -10.0]));
        let rotate = request(&mut editor, json!({"action":"rotate","angle":90})).unwrap();
        assert_eq!(rotate["size"], json!({"width":40,"height":80}));
        let undo = request(&mut editor, json!({"action":"undo"})).unwrap();
        assert_eq!(undo["size"], crop["size"]);
        assert_eq!(undo["can_redo"], true);
        assert!(undo["append"].is_null());
        assert_eq!(request(&mut editor, json!({"action":"redo"})).unwrap()["size"], rotate["size"]);
        request(&mut editor, json!({"action":"undo"})).unwrap();
        let flip = request(&mut editor, json!({"action":"flip","horizontal":true})).unwrap();
        assert_eq!(flip["append"]["matrix"], json!([-1.0, 0.0, 0.0, 1.0, 80.0, 0.0]));
        assert_eq!(flip["can_redo"], false);
        assert_eq!(request(&mut editor, json!({"action":"redo"})).unwrap()["size"], flip["size"]);
        let original = request(&mut editor, json!({"action":"reset"})).unwrap();
        assert_eq!(original["size"], json!({"width":160,"height":90}));
        assert_eq!(original["active"], 0);
    }

    #[test]
    fn undo_redo_and_edit_are_consistent_for_every_short_history() {
        for trace in 0usize..5usize.pow(5) {
            let mut pending = trace;
            let mut editor = open();
            let initial = (160, 90);
            let mut past = vec![initial];
            let mut future = Vec::new();
            for _ in 0..5 {
                let action = pending % 5;
                pending /= 5;
                let (width, height) = *past.last().unwrap();
                let result = match action {
                    0 => {
                        past.push((height,width));
                        future.clear();
                        json!({"action":"rotate","angle":90})
                    }
                    1 => {
                        past.push((width,height));
                        future.clear();
                        json!({"action":"flip","horizontal":true})
                    }
                    2 => {
                        if past.len() > 1 { future.push(past.pop().unwrap()); }
                        json!({"action":"undo"})
                    }
                    3 => {
                        if let Some(size) = future.pop() { past.push(size); }
                        json!({"action":"redo"})
                    }
                    _ => {
                        future.clear();
                        past.truncate(1);
                        json!({"action":"reset"})
                    }
                };
                let view = request(&mut editor, result).unwrap();
                let (width,height) = *past.last().unwrap();
                assert_eq!(view["size"], json!({"width":width,"height":height}), "trace {trace}");
                assert_eq!(view["active"], past.len() - 1);
                assert_eq!(view["can_redo"], !future.is_empty());
            }
        }
    }

    #[test]
    fn drag_and_manual_crop_keep_the_image_edges() {
        let mut editor = open();
        let editor = editor.as_mut().unwrap();
        assert_eq!(editor.geometry(1, 81.0, -5.0, 80.0, 45.0), Some([160.0, 0.0, 0.0, 0.0]));
        assert_eq!(editor.geometry(2, 160.0, 90.0, 160.0, 90.0), Some([159.0, 89.0, 1.0, 1.0]));
        assert_eq!(editor.geometry(2, 100.0, 50.0, 20.0, 10.0), Some([20.0, 10.0, 80.0, 40.0]));
        assert_eq!(editor.geometry(0, 0.0, 0.0, 160.0, 90.0), None);
        assert_eq!(editor.geometry(0, 160.0, 0.0, 1.0, 1.0), None);
        assert_eq!(editor.geometry(3, 80.0, 0.0, 0.0, 0.0), Some([45.0, 0.0, 0.0, 0.0]));
        assert!(matches!(editor.edit(Command::Crop {x:150.0,y:0.0,width:20.0,height:20.0}),
            Err(error) if error == CROP_ERROR));
        assert_eq!(rotation(editor.size(), 45.0).unwrap().0, Size {width:177,height:177});
        assert!(rotation(editor.size(), f64::NAN).is_err());
    }

    #[test]
    fn filename_and_format_preserve_the_download_folder() {
        let mut editor = open();
        assert_eq!(request(&mut editor, json!({"action":"export","format":"png"})).unwrap()["filename"],
            "商品详情/主图_01_100000000002_20261210-120000.png");
        assert_eq!(export_name("素材.首图.jpeg", "webp"), Ok("素材.首图.webp".into()));
        assert_eq!(export_name(".开头", "jpeg"), Ok(".开头.jpg".into()));
        for name in ["../photo.jpg", "C:/photo.jpg", "\\photo.jpg", "//photo.jpg", "aux.jpg", "素材/COM¹.png"] {
            assert_eq!(export_name(name, "jpeg"), Err(NAME_ERROR), "{name}");
        }
        assert_eq!(export_name("file.jpg", "svg+xml"), Err(NAME_ERROR));
    }

    #[test]
    fn single_sided_resize_preserves_rounding_and_limit_errors() {
        let plan = |source_width, source_height, width, height| {
            converted_size(json!({"source_width":source_width,"source_height":source_height,
                "width":width,"height":height}))
        };
        assert_eq!(plan(160, 90, 80, 0).unwrap(), json!({"width":80,"height":45}));
        assert_eq!(plan(160, 90, 0, 45).unwrap(), json!({"width":80,"height":45}));
        assert_eq!(plan(7, 1, 4, 0).unwrap(), json!({"width":4,"height":1}));
        assert!(plan(160, 2, 1, 0).is_err());
        assert!(plan(12_000, 12_000, 10_000, 10_000).is_err());
    }
}
