use js_sys::{Array, Error, Function, Object, Promise, Reflect};
use wasm_bindgen::{JsCast, JsValue, closure::Closure, UnwrapThrowExt};
use wasm_bindgen_futures::JsFuture;

pub(crate) type BResult<T> = Result<T, JsValue>;
pub(super) const SETTINGS: &str = "standaloneSettings";

#[derive(Clone, Debug, Default)]
pub(crate) struct J(pub JsValue);

impl From<JsValue> for J {
    fn from(value: JsValue) -> Self { Self(value) }
}

impl From<&str> for J {
    fn from(value: &str) -> Self { Self(JsValue::from_str(value)) }
}

impl From<&String> for J {
    fn from(value: &String) -> Self { value.as_str().into() }
}

impl From<String> for J {
    fn from(value: String) -> Self { value.as_str().into() }
}

impl From<bool> for J {
    fn from(value: bool) -> Self { Self(JsValue::from_bool(value)) }
}

impl From<f64> for J {
    fn from(value: f64) -> Self { Self(JsValue::from_f64(value)) }
}

impl From<u32> for J {
    fn from(value: u32) -> Self { f64::from(value).into() }
}

impl From<i32> for J {
    fn from(value: i32) -> Self { f64::from(value).into() }
}

impl J {
    pub fn get(&self, key: &str) -> Self {
        if self.none() {
            return Self::default();
        }
        let object = if self.0.is_string() || self.0.as_f64().is_some() || self.0.as_bool().is_some() {
            global().m("Object", std::slice::from_ref(self)).0
        } else {
            self.0.clone()
        };
        Self(Reflect::get(&object, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED))
    }

    pub fn at(&self, index: u32) -> Self {
        Self(Reflect::get_u32(&self.0, index).unwrap_or(JsValue::UNDEFINED))
    }

    pub fn set(&self, key: &str, value: impl Into<Self>) {
        Reflect::set(&self.0, &JsValue::from_str(key), &value.into().0).unwrap_throw();
    }

    pub fn call(&self, method: &str, arguments: &[Self]) -> BResult<Self> {
        let function: Function = Reflect::get(&self.0, &JsValue::from_str(method))?
            .dyn_into().map_err(|_| error(format!("浏览器接口不可用（{method}）")))?;
        function.apply(&self.0, &array(arguments.iter().cloned())).map(Self)
    }

    pub fn m(&self, method: &str, arguments: &[Self]) -> Self {
        self.call(method, arguments).unwrap_throw()
    }

    pub fn string(&self) -> String {
        self.0.as_string().unwrap_or_default()
    }

    pub fn num(&self) -> f64 {
        self.0.as_f64().unwrap_or(f64::NAN)
    }

    pub fn truthy(&self) -> bool { self.0.is_truthy() }
    pub fn none(&self) -> bool { self.0.is_undefined() || self.0.is_null() }

    pub fn items(&self) -> Vec<Self> {
        if self.none() {
            return Vec::new();
        }
        Array::from(&self.0).iter().map(Self).collect()
    }

    pub async fn wait(self) -> BResult<Self> {
        JsFuture::from(Promise::resolve(&self.0)).await.map(Self)
    }

    pub fn on(&self, name: &str, capture: bool, mut listener: impl FnMut(Self) + 'static) {
        let callback = js_fn(move |event| {
            listener(event);
            Self::default()
        });
        self.m("addEventListener", &[name.into(), callback, capture.into()]);
    }
}

fn array(values: impl IntoIterator<Item = J>) -> Array {
    values.into_iter().map(|value| value.0).collect()
}

pub(crate) fn list(values: impl IntoIterator<Item = J>) -> J {
    J(array(values).into())
}

pub(crate) fn obj(fields: &[(&str, J)]) -> J {
    let value = J(Object::new().into());
    for (key, property) in fields {
        value.set(key, property.clone());
    }
    value
}

pub(crate) fn global() -> J { J(js_sys::global().into()) }
pub(crate) fn chrome() -> J { global().get("chrome") }
pub(crate) fn document() -> J { global().get("document") }

pub(super) async fn send_request(payload: J) -> BResult<J> {
    let reply = chrome().get("runtime").call("sendMessage", &[payload])?.wait().await?;
    if reply.get("ok").truthy() {
        return Ok(reply);
    }
    let reason = reply.get("error").string();
    Err(error(if reason.is_empty() { "扩展没有返回结果" } else { &reason }))
}

pub(crate) fn error(message: impl AsRef<str>) -> JsValue {
    Error::new(message.as_ref()).into()
}

pub(crate) fn message(value: &JsValue) -> String {
    let value = J(value.clone());
    let text = value.get("message").string();
    if text.is_empty() {
        global().call("String", &[value]).map(|text| text.string()).unwrap_or_default()
    } else {
        text
    }
}

pub(crate) fn js_fn(mut action: impl FnMut(J) -> J + 'static) -> J {
    let callback = Closure::wrap(Box::new(move |value: JsValue| action(J(value)).0) as Box<dyn FnMut(JsValue) -> JsValue>);
    J(callback.into_js_value())
}

pub(crate) fn js_fn2(mut action: impl FnMut(J, J) -> J + 'static) -> J {
    let callback = Closure::wrap(Box::new(move |first: JsValue, second: JsValue| action(J(first), J(second)).0)
        as Box<dyn FnMut(JsValue, JsValue) -> JsValue>);
    J(callback.into_js_value())
}

