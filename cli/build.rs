// Compila as listas de bloqueio de filters/ no formato binário do adblock-rust.
// O executável embute o resultado e só desserializa na partida, sem o pico de
// memória e o tempo de interpretar cerca de 110 mil regras a cada execução.
fn main() {
    #[cfg(feature = "desktop")]
    filters::compile();
}

#[cfg(feature = "desktop")]
mod filters {
    use adblock::{
        Engine,
        lists::{FilterSet, ParseOptions, RuleTypes},
    };
    use std::path::PathBuf;

    pub fn compile() {
        let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
        for name in ["ads", "tracking"] {
            let source = format!("../filters/{name}.txt");
            println!("cargo::rerun-if-changed={source}");
            let text = std::fs::read_to_string(&source)
                .unwrap_or_else(|error| panic!("{source}: {error}"));
            let mut set = FilterSet::new(false);
            set.add_filter_list(
                text,
                ParseOptions {
                    rule_types: RuleTypes::NetworkOnly,
                    ..Default::default()
                },
            );
            std::fs::write(
                out.join(format!("{name}.dat")),
                Engine::new_with_filter_set(set).serialize(),
            )
            .expect("write filter engine");
        }
    }
}
