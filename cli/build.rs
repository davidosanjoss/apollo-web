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
        let mut published = u64::MAX;
        for name in ["ads", "tracking"] {
            let source = format!("../filters/{name}.txt");
            println!("cargo::rerun-if-changed={source}");
            let text = std::fs::read_to_string(&source)
                .unwrap_or_else(|error| panic!("{source}: {error}"));
            published = published
                .min(version(&text).unwrap_or_else(|| {
                    panic!("{source}: cabeçalho sem '! Version: AAAAMMDDhhmm'")
                }));
            let mut set = FilterSet::new(false);
            set.add_filter_list(
                text,
                ParseOptions {
                    rule_types: RuleTypes::All,
                    ..Default::default()
                },
            );
            std::fs::write(
                out.join(format!("{name}.dat")),
                Engine::new_with_filter_set(set).serialize(),
            )
            .expect("write filter engine");
        }
        // The browser reminds the user when these lists get old.
        println!("cargo::rustc-env=APOLLO_FILTERS_UPDATED={published}");
    }

    /// Reads `! Version: YYYYMMDDhhmm` from a list header as Unix seconds.
    fn version(text: &str) -> Option<u64> {
        let digits = text
            .lines()
            .take(16)
            .find_map(|line| line.strip_prefix("! Version: "))?
            .trim();
        let field = |range: std::ops::Range<usize>| digits.get(range)?.parse::<i64>().ok();
        let (year, month, day) = (field(0..4)?, field(4..6)?, field(6..8)?);
        let (hour, minute) = (field(8..10).unwrap_or(0), field(10..12).unwrap_or(0));
        // Days from the civil date, after Howard Hinnant's algorithm.
        let year = if month <= 2 { year - 1 } else { year };
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        let days = era * 146_097 + day_of_era - 719_468;
        u64::try_from(days * 86_400 + hour * 3600 + minute * 60).ok()
    }
}
