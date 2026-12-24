//! Minimal, zero-dependency RFC 8259 JSON writer using only `std`.
//! Non-finite `f64` values (`NaN`, `+-Infinity`) serialize as `null` so output
//! is always valid JSON.

use std::fmt::Write;

#[derive(Default, Clone)]
pub struct Json {
    buf: String,
}

impl Json {
    pub fn new() -> Self {
        Self {
            buf: String::with_capacity(4096),
        }
    }

    pub fn into_string(self) -> String {
        self.buf
    }

    pub fn raw(&mut self, fragment: &str) {
        self.buf.push_str(fragment);
    }

    pub fn str_val(&mut self, s: &str) {
        write_escaped_str(&mut self.buf, s);
    }

    pub fn bool_val(&mut self, v: bool) {
        self.buf.push_str(if v { "true" } else { "false" });
    }

    pub fn null_val(&mut self) {
        self.buf.push_str("null");
    }

    pub fn u64_val(&mut self, v: u64) {
        let _ = write!(self.buf, "{v}");
    }

    pub fn u128_val(&mut self, v: u128) {
        // Values above IEEE-754 exact integer precision still fit as JSON numbers,
        // while keeping full decimal digits intact.
        let _ = write!(self.buf, "{v}");
    }

    pub fn usize_val(&mut self, v: usize) {
        let _ = write!(self.buf, "{v}");
    }

    pub fn f64_val(&mut self, v: f64) {
        if !v.is_finite() {
            self.buf.push_str("null");
            return;
        }
        let clean = if v == 0.0 { 0.0 } else { v };
        let _ = write!(self.buf, "{clean}");
    }

    pub fn opt_f64(&mut self, v: Option<f64>) {
        match v {
            Some(x) => self.f64_val(x),
            None => self.null_val(),
        }
    }

    pub fn opt_str(&mut self, v: Option<&str>) {
        match v {
            Some(s) => self.str_val(s),
            None => self.null_val(),
        }
    }

    pub fn object(&mut self, f: impl FnOnce(&mut Obj<'_>)) {
        self.buf.push('{');
        let mut obj = Obj {
            json: self,
            first: true,
        };
        f(&mut obj);
        self.buf.push('}');
    }

    pub fn array(&mut self, f: impl FnOnce(&mut Arr<'_>)) {
        self.buf.push('[');
        let mut arr = Arr {
            json: self,
            first: true,
        };
        f(&mut arr);
        self.buf.push(']');
    }
}

pub struct Obj<'a> {
    json: &'a mut Json,
    first: bool,
}

impl<'a> Obj<'a> {
    fn key(&mut self, name: &str) {
        if !self.first {
            self.json.buf.push(',');
        }
        self.first = false;
        write_escaped_str(&mut self.json.buf, name);
        self.json.buf.push(':');
    }

    pub fn field_str(&mut self, name: &str, v: &str) {
        self.key(name);
        self.json.str_val(v);
    }

    pub fn field_opt_str(&mut self, name: &str, v: Option<&str>) {
        self.key(name);
        self.json.opt_str(v);
    }

    pub fn field_bool(&mut self, name: &str, v: bool) {
        self.key(name);
        self.json.bool_val(v);
    }

    pub fn field_u64(&mut self, name: &str, v: u64) {
        self.key(name);
        self.json.u64_val(v);
    }

    pub fn field_u128(&mut self, name: &str, v: u128) {
        self.key(name);
        self.json.u128_val(v);
    }

    pub fn field_usize(&mut self, name: &str, v: usize) {
        self.key(name);
        self.json.usize_val(v);
    }

    pub fn field_f64(&mut self, name: &str, v: f64) {
        self.key(name);
        self.json.f64_val(v);
    }

    pub fn field_opt_f64(&mut self, name: &str, v: Option<f64>) {
        self.key(name);
        self.json.opt_f64(v);
    }

    pub fn field_null(&mut self, name: &str) {
        self.key(name);
        self.json.null_val();
    }

    pub fn field_raw(&mut self, name: &str, raw_json: &str) {
        self.key(name);
        self.json.raw(raw_json);
    }

    pub fn field_object(&mut self, name: &str, f: impl FnOnce(&mut Obj<'_>)) {
        self.key(name);
        self.json.object(f);
    }

    pub fn field_array(&mut self, name: &str, f: impl FnOnce(&mut Arr<'_>)) {
        self.key(name);
        self.json.array(f);
    }
}

pub struct Arr<'a> {
    json: &'a mut Json,
    first: bool,
}

impl<'a> Arr<'a> {
    fn comma(&mut self) {
        if !self.first {
            self.json.buf.push(',');
        }
        self.first = false;
    }

    pub fn elem_str(&mut self, v: &str) {
        self.comma();
        self.json.str_val(v);
    }

    pub fn elem_f64(&mut self, v: f64) {
        self.comma();
        self.json.f64_val(v);
    }

    pub fn elem_object(&mut self, f: impl FnOnce(&mut Obj<'_>)) {
        self.comma();
        self.json.object(f);
    }

    pub fn elem_array(&mut self, f: impl FnOnce(&mut Arr<'_>)) {
        self.comma();
        self.json.array(f);
    }
}

pub fn write_escaped_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn error_envelope(message: &str) -> String {
    let mut json = Json::new();
    json.object(|o| {
        o.field_bool("ok", false);
        o.field_str("error", message);
    });
    json.into_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_control_characters_and_non_finite_floats() {
        let mut json = Json::new();
        json.object(|o| {
            o.field_str("msg", "quote\"slash\\tab\tnewline\n\x01");
            o.field_f64("nan", f64::NAN);
            o.field_f64("inf", f64::INFINITY);
            o.field_f64("neg_zero", -0.0);
            o.field_array("items", |a| {
                a.elem_str("a");
                a.elem_f64(1.5);
            });
        });
        assert_eq!(
            json.into_string(),
            r#"{"msg":"quote\"slash\\tab\tnewline\n\u0001","nan":null,"inf":null,"neg_zero":0,"items":["a",1.5]}"#
        );
    }
}
