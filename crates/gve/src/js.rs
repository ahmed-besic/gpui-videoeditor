//! Runs a scene module in QuickJS and turns each `frame(t)` result into a [`Node`] tree.

use anyhow::{Context as _, Result, anyhow};
use rquickjs::{CatchResultExt, Context, Function, Module, Object, Runtime};
use serde::Deserialize;

use crate::bridge::Node;

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Meta {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration: f64,
}

impl Meta {
    pub fn total_frames(&self) -> u32 {
        (self.duration * f64::from(self.fps)).round() as u32
    }
}

pub struct Scene {
    // Field order matters: the context must drop before its runtime.
    context: Context,
    _runtime: Runtime,
    pub meta: Meta,
}

impl Scene {
    pub fn load(path: &str) -> Result<Self> {
        let source = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
        let runtime = Runtime::new()?;
        let context = Context::full(&runtime)?;
        let meta = context.with(|ctx| -> Result<Meta> {
            let (module, done) = Module::declare(ctx.clone(), path, source)
                .and_then(|m| m.eval())
                .catch(&ctx)
                .map_err(|e| anyhow!("{path}: {e}"))?;
            done.finish::<()>()
                .catch(&ctx)
                .map_err(|e| anyhow!("{path}: {e}"))?;
            let frame: Function = module
                .get("default")
                .context("scene has no default export")?;
            ctx.globals().set("__gve_frame", frame)?;
            let meta: Object = module.get("meta").context("scene has no `meta` export")?;
            let json = ctx
                .json_stringify(meta)?
                .context("meta is not JSON")?
                .to_string()?;
            serde_json::from_str(&json).context("invalid meta")
        })?;
        Ok(Self {
            context,
            _runtime: runtime,
            meta,
        })
    }

    /// Calls the scene's `frame({t, fps, width, height})` and parses the returned tree.
    pub fn frame(&self, t: f64) -> Result<Node> {
        let Meta {
            width, height, fps, ..
        } = self.meta;
        self.context.with(|ctx| -> Result<Node> {
            let frame: Function = ctx.globals().get("__gve_frame")?;
            let args = Object::new(ctx.clone())?;
            args.set("t", t)?;
            args.set("fps", fps)?;
            args.set("width", width)?;
            args.set("height", height)?;
            let tree: rquickjs::Value = frame
                .call((args,))
                .catch(&ctx)
                .map_err(|e| anyhow!("frame(t={t}): {e}"))?;
            let json = ctx
                .json_stringify(tree)?
                .context("frame returned undefined")?
                .to_string()?;
            serde_json::from_str(&json)
                .with_context(|| format!("frame(t={t}) returned an invalid tree"))
        })
    }
}
