use ort::environment::Environment;
use std::sync::OnceLock;

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

pub fn shared_ort_env() -> Result<&'static Environment, String> {
    let res = ORT_ENV.get_or_init(|| {
        ort::init()
            .with_name("voxloop-server")
            .build()
            .map_err(|e| format!("failed to initialize ONNX Runtime environment: {e}"))
    });
    match res {
        Ok(env) => Ok(env),
        Err(msg) => Err(msg.clone()),
    }
}
