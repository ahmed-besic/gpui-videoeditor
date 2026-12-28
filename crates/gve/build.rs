//! Compiles MathJax to QuickJS bytecode: parsing its 1.6 MB takes 50 ms, reading the bytecode 4.

use std::{env, error::Error, fs, path::Path};

use rquickjs::{Context, Module, Runtime, module::WriteOptions};

fn main() -> Result<(), Box<dyn Error>> {
    let source = "../../js/math/mathjax.js";
    println!("cargo::rerun-if-changed={source}");
    let context = Context::full(&Runtime::new()?)?;
    let bytecode = context.with(|ctx| {
        Module::declare(ctx, "gve:mathjax.js", fs::read(source)?)?
            .write(WriteOptions {
                strip_source: true,
                ..WriteOptions::default()
            })
            .map_err(Box::<dyn Error>::from)
    })?;
    let out = Path::new(&env::var("OUT_DIR")?).join("mathjax.qjs");
    fs::write(out, bytecode)?;
    Ok(())
}
