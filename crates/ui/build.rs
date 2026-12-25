fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("cupertino".into());
    slint_build::compile_with_config("../app/ui/app.slint", config).expect("slint compile");
}
