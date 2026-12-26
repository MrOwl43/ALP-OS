// SPDX-License-Identifier: AGPL-3.0-or-later
//! The part of the photo service's machine-learning protocol (Immich
//! v3.3.3) that smart search uses.
//!
//! - `GET /ping` answers `pong`; the photo service uses it to see whether
//!   the server is up.
//! - `GET /status` says whether the models can be used ([`crate::health`]);
//!   ours, for alpd.
//! - `POST /predict` takes a form with `entries` (JSON naming the task),
//!   and either `image` (the preview's bytes) or `text` (the search text).
//!   For `{"clip":{"visual":{"modelName":...}}}` it answers
//!   `{"clip":"[...]","imageHeight":h,"imageWidth":w}`; for
//!   `{"clip":{"textual":{"modelName":...}}}` it answers `{"clip":"[...]"}`.
//!   The embedding is a JSON array written as a string, as Immich's own
//!   server does.
//!
//! Faces, text in pictures (OCR) and anything else are refused with 422:
//! faces are done by `alp-faces`, and the rest is off (ADR 0015, 0056).

use crate::health::Health;
use crate::http::{self, Request};
use serde_json::Value;

/// What the models do. The real one is in `engine` (feature `onnx`);
/// tests use a stand-in.
pub trait Engine {
    /// Embedding of a picture, and the decoded picture's height and width.
    fn image(&mut self, model: &str, bytes: &[u8])
    -> Result<(Vec<f32>, usize, usize), EngineError>;
    /// Embedding of a search text.
    fn text(&mut self, model: &str, text: &str) -> Result<Vec<f32>, EngineError>;
    /// One step of what a first search would otherwise wait for; `true` when
    /// nothing is left to do.
    fn warm(&mut self) -> Result<bool, EngineError> {
        Ok(true)
    }
    /// Frees models that have not been used for a while.
    fn unload_idle(&mut self) {}
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// Not a model this server serves: 422.
    UnknownModel(String),
    /// The input could not be read (a broken picture): 400.
    BadInput(String),
    /// The model files are missing, damaged or failed to run: 500.
    Internal(String),
}

/// A finished answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

fn json(status: u16, v: &Value) -> Answer {
    Answer {
        status,
        content_type: "application/json",
        body: v.to_string().into_bytes(),
    }
}

fn error(status: u16, detail: &str) -> Answer {
    json(status, &serde_json::json!({ "detail": detail }))
}

/// Largest search text accepted from the form, in bytes.
pub const MAX_TEXT: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Task {
    Visual(String),
    Textual(String),
}

fn task(entries: &[u8]) -> Result<Task, Answer> {
    let v: Value =
        serde_json::from_slice(entries).map_err(|_| error(422, "entries is not JSON"))?;
    let obj = v
        .as_object()
        .ok_or_else(|| error(422, "entries is not an object"))?;
    if obj.len() != 1 {
        return Err(error(422, "exactly one task is served: clip"));
    }
    let clip = obj
        .get("clip")
        .and_then(Value::as_object)
        .ok_or_else(|| error(422, "only clip is served"))?;
    if clip.len() != 1 {
        return Err(error(422, "clip needs exactly one of visual or textual"));
    }
    let (kind, cfg) = clip.iter().next().ok_or_else(|| error(422, "empty clip"))?;
    let name = cfg
        .get("modelName")
        .and_then(Value::as_str)
        .ok_or_else(|| error(422, "clip without modelName"))?
        .to_string();
    match kind.as_str() {
        "visual" => Ok(Task::Visual(name)),
        "textual" => Ok(Task::Textual(name)),
        _ => Err(error(422, "clip needs visual or textual")),
    }
}

/// Writes an embedding the way the photo service reads it.
pub fn embedding_text(v: &[f32]) -> Option<String> {
    let mut s = String::with_capacity(v.len() * 12 + 2);
    s.push('[');
    for (i, x) in v.iter().enumerate() {
        if !x.is_finite() {
            return None;
        }
        if i > 0 {
            s.push(',');
        }
        s.push_str(&x.to_string());
    }
    s.push(']');
    Some(s)
}

fn engine_error(e: EngineError) -> Answer {
    match e {
        EngineError::UnknownModel(m) => error(422, &format!("model {m} is not served here")),
        EngineError::BadInput(m) => error(400, &m),
        EngineError::Internal(m) => error(500, &m),
    }
}

fn predict(req: &Request, engine: &mut dyn Engine) -> Answer {
    let Some(ct) = req.header("content-type") else {
        return error(400, "no content type");
    };
    let parts = match http::multipart(ct, &req.body, 8) {
        Ok(p) => p,
        Err(e) => return error(400, &e),
    };
    let field = |name: &str| {
        parts
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.data.as_slice())
    };
    let Some(entries) = field("entries") else {
        return error(422, "no entries");
    };
    let task = match task(entries) {
        Ok(t) => t,
        Err(a) => return a,
    };
    match task {
        Task::Visual(model) => {
            let Some(image) = field("image").filter(|b| !b.is_empty()) else {
                return error(400, "clip visual needs an image");
            };
            match engine.image(&model, image) {
                Ok((v, h, w)) => match embedding_text(&v) {
                    Some(s) => json(
                        200,
                        &serde_json::json!({ "clip": s, "imageHeight": h, "imageWidth": w }),
                    ),
                    None => error(500, "the model gave a number that is not finite"),
                },
                Err(e) => engine_error(e),
            }
        }
        Task::Textual(model) => {
            let Some(text) = field("text") else {
                return error(400, "clip textual needs text");
            };
            if text.len() > MAX_TEXT {
                return error(400, "text too long");
            }
            let Ok(text) = std::str::from_utf8(text) else {
                return error(400, "text is not UTF-8");
            };
            match engine.text(&model, text) {
                Ok(v) => match embedding_text(&v) {
                    Some(s) => json(200, &serde_json::json!({ "clip": s })),
                    None => error(500, "the model gave a number that is not finite"),
                },
                Err(e) => engine_error(e),
            }
        }
    }
}

fn path(req: &Request) -> &str {
    req.path.split('?').next().unwrap_or("")
}

/// The answer to `/ping`, which needs no model; `None` for the rest.
pub fn ping(req: &Request) -> Option<Answer> {
    (matches!(req.method.as_str(), "GET" | "HEAD") && path(req) == "/ping").then(|| Answer {
        status: 200,
        content_type: "text/plain; charset=utf-8",
        body: b"pong".to_vec(),
    })
}

/// The answer to `/status`, which needs no model either.
pub fn status(req: &Request, health: &Health) -> Option<Answer> {
    (req.method == "GET" && path(req) == "/status").then(|| {
        json(
            200,
            &serde_json::to_value(health.report()).unwrap_or(Value::Null),
        )
    })
}

/// Answers one request.
pub fn handle(req: &Request, engine: &mut dyn Engine) -> Answer {
    if let Some(a) = ping(req) {
        return a;
    }
    match (req.method.as_str(), path(req)) {
        ("GET", "/") => json(
            200,
            &serde_json::json!({ "message": "ALP-OS smart search" }),
        ),
        ("POST", "/predict") => predict(req, engine),
        (_, "/ping" | "/predict" | "/") => error(405, "method not allowed"),
        _ => error(404, "not found"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stand-in models: a picture gives [len, 0, 0], a text [0, len, 0].
    struct Fake;

    impl Engine for Fake {
        fn image(
            &mut self,
            model: &str,
            b: &[u8],
        ) -> Result<(Vec<f32>, usize, usize), EngineError> {
            if model != "m" {
                return Err(EngineError::UnknownModel(model.into()));
            }
            if b == b"broken" {
                return Err(EngineError::BadInput("cannot read the picture".into()));
            }
            Ok((vec![b.len() as f32, 0.0, 0.0], 3, 4))
        }
        fn text(&mut self, model: &str, t: &str) -> Result<Vec<f32>, EngineError> {
            if model != "m" {
                return Err(EngineError::UnknownModel(model.into()));
            }
            if t == "nan" {
                return Ok(vec![f32::NAN]);
            }
            Ok(vec![0.0, t.chars().count() as f32, 0.5])
        }
    }

    fn form(fields: &[(&str, &[u8])]) -> Request {
        let mut body = Vec::new();
        for (name, data) in fields {
            body.extend_from_slice(
                format!("--B\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n")
                    .as_bytes(),
            );
            body.extend_from_slice(data);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(b"--B--\r\n");
        Request {
            method: "POST".into(),
            path: "/predict".into(),
            headers: vec![(
                "content-type".into(),
                "multipart/form-data; boundary=B".into(),
            )],
            body,
            keep_alive: true,
        }
    }

    fn body(a: &Answer) -> Value {
        serde_json::from_slice(&a.body).unwrap()
    }

    #[test]
    fn ping_answers_pong() {
        let r = Request {
            method: "GET".into(),
            path: "/ping".into(),
            headers: vec![],
            body: vec![],
            keep_alive: true,
        };
        let a = handle(&r, &mut Fake);
        assert_eq!((a.status, a.body.as_slice()), (200, &b"pong"[..]));
        let a = handle(
            &Request {
                path: "/nope".into(),
                ..r.clone()
            },
            &mut Fake,
        );
        assert_eq!(a.status, 404);
        let a = handle(
            &Request {
                method: "DELETE".into(),
                ..r
            },
            &mut Fake,
        );
        assert_eq!(a.status, 405);
    }

    #[test]
    fn a_picture_gets_its_embedding_and_size() {
        let a = handle(
            &form(&[
                (
                    "entries",
                    br#"{"clip":{"visual":{"modelName":"m","options":{}}}}"#,
                ),
                ("image", b"12345"),
            ]),
            &mut Fake,
        );
        assert_eq!(a.status, 200);
        let v = body(&a);
        assert_eq!(v["clip"], "[5,0,0]");
        assert_eq!(
            (v["imageHeight"].as_u64(), v["imageWidth"].as_u64()),
            (Some(3), Some(4))
        );
    }

    #[test]
    fn a_text_gets_its_embedding() {
        let a = handle(
            &form(&[
                (
                    "entries",
                    br#"{"clip":{"textual":{"modelName":"m","options":{"language":"he"}}}}"#,
                ),
                ("text", "μνβ".as_bytes()),
            ]),
            &mut Fake,
        );
        assert_eq!(a.status, 200);
        assert_eq!(body(&a)["clip"], "[0,3,0.5]");
    }

    #[test]
    fn other_tasks_and_bad_input_are_refused() {
        type Fields<'a> = &'a [(&'a str, &'a [u8])];
        let cases: [(Fields, u16); 9] = [
            (
                &[
                    ("entries", br#"{"facial-recognition":{}}"#),
                    ("image", b"x"),
                ],
                422,
            ),
            (
                &[(
                    "entries",
                    br#"{"clip":{"visual":{"modelName":"m"}},"ocr":{}}"#,
                )],
                422,
            ),
            (
                &[("entries", br#"{"clip":{"visual":{}}}"#), ("image", b"x")],
                422,
            ),
            (&[("entries", b"not json"), ("image", b"x")], 422),
            (&[("image", b"x")], 422),
            (
                &[
                    ("entries", br#"{"clip":{"visual":{"modelName":"other"}}}"#),
                    ("image", b"x"),
                ],
                422,
            ),
            (
                &[("entries", br#"{"clip":{"visual":{"modelName":"m"}}}"#)],
                400,
            ),
            (
                &[
                    ("entries", br#"{"clip":{"visual":{"modelName":"m"}}}"#),
                    ("image", b"broken"),
                ],
                400,
            ),
            (
                &[
                    ("entries", br#"{"clip":{"textual":{"modelName":"m"}}}"#),
                    ("text", b"\xff"),
                ],
                400,
            ),
        ];
        for (fields, status) in cases {
            assert_eq!(
                handle(&form(fields), &mut Fake).status,
                status,
                "{fields:?}"
            );
        }
        let nan = form(&[
            ("entries", br#"{"clip":{"textual":{"modelName":"m"}}}"#),
            ("text", b"nan"),
        ]);
        assert_eq!(handle(&nan, &mut Fake).status, 500);
        let long = "a".repeat(MAX_TEXT + 1);
        let long = form(&[
            ("entries", br#"{"clip":{"textual":{"modelName":"m"}}}"#),
            ("text", long.as_bytes()),
        ]);
        assert_eq!(handle(&long, &mut Fake).status, 400);
    }

    #[test]
    fn embedding_text_is_a_json_array() {
        let s = embedding_text(&[0.25, -1.0, 3.5e-5]).unwrap();
        let v: Vec<f32> = serde_json::from_str(&s).unwrap();
        assert_eq!(v, vec![0.25, -1.0, 3.5e-5]);
        assert!(embedding_text(&[f32::INFINITY]).is_none());
    }
}
