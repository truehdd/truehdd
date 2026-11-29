//! Minimal JSON escaping, so machine-readable output stays parseable
//! whatever appears in a path or a log message.

pub fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');
    for c in value.chars() {
        match c {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if (c as u32) < 0x20 => escaped.push_str(&format!("\\u{:04x}", c as u32)),
            c => escaped.push(c),
        }
    }
    escaped.push('"');
    escaped
}

/// The key-value pairs of a log record, as members to append to its JSON object.
#[derive(Default)]
pub struct Members(pub String);

impl<'kvs> log::kv::VisitSource<'kvs> for Members {
    fn visit_pair(
        &mut self,
        key: log::kv::Key<'kvs>,
        value: log::kv::Value<'kvs>,
    ) -> Result<(), log::kv::Error> {
        self.0.push(',');
        self.0.push_str(&escape(key.as_str()));
        self.0.push(':');
        value.visit(self)
    }
}

impl<'v> log::kv::VisitValue<'v> for Members {
    fn visit_any(&mut self, value: log::kv::Value) -> Result<(), log::kv::Error> {
        self.0.push_str(&escape(&value.to_string()));
        Ok(())
    }

    fn visit_null(&mut self) -> Result<(), log::kv::Error> {
        self.0.push_str("null");
        Ok(())
    }

    fn visit_u64(&mut self, value: u64) -> Result<(), log::kv::Error> {
        self.0.push_str(&value.to_string());
        Ok(())
    }

    fn visit_i64(&mut self, value: i64) -> Result<(), log::kv::Error> {
        self.0.push_str(&value.to_string());
        Ok(())
    }

    fn visit_f64(&mut self, value: f64) -> Result<(), log::kv::Error> {
        if value.is_finite() {
            self.0.push_str(&value.to_string());
            Ok(())
        } else {
            self.visit_null()
        }
    }

    fn visit_bool(&mut self, value: bool) -> Result<(), log::kv::Error> {
        self.0.push_str(&value.to_string());
        Ok(())
    }

    fn visit_str(&mut self, value: &str) -> Result<(), log::kv::Error> {
        self.0.push_str(&escape(value));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Members;
    use log::kv::{Source, Value};

    #[test]
    fn the_fields_of_a_record_keep_their_json_types() {
        let fields = [
            ("event", Value::from("progress")),
            ("frames", Value::from(64u64)),
            ("time", Value::from(1.5)),
            ("totalFrames", Value::null()),
        ];
        let mut members = Members::default();
        fields.visit(&mut members).unwrap();

        assert_eq!(
            members.0,
            r#","event":"progress","frames":64,"time":1.5,"totalFrames":null"#
        );
    }
}
