//! Dedicated fixture exporting an incompatible WIT version (spec 05).
wit_bindgen::generate!({
    path: "wit/wrong.wit",
    world: "model-provider-plugin",
});

struct WrongWitPlugin;

impl exports::myrias::plugin::model_provider::Guest for WrongWitPlugin {
    fn ping() -> String {
        "wrong-version".to_string()
    }
}

export!(WrongWitPlugin);
