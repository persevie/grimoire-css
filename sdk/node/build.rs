fn main() {
  napi_build::setup();
  for name in [
    "GCSS_ENGINE_VERSION",
    "GCSS_ENGINE_SOURCE_HASH",
    "GCSS_BINDING_BUILD_ID",
    "GCSS_SDK_VERSION",
  ] {
    println!("cargo:rerun-if-env-changed={name}");
    let value = std::env::var(name).expect("run node scripts/build-engine.cjs first");
    println!("cargo:rustc-env={name}={value}");
  }
  println!(
    "cargo:rustc-env=GCSS_TARGET={}",
    std::env::var("TARGET").unwrap()
  );
}
