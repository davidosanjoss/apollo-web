mod timers;

use apollo_engine::{Node, layout::forms::valid_script_id};
use rquickjs::{Context, Function, Persistent, Runtime};
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use timers::Timers;

const MAX_IDS: usize = 256;
const MAX_SCRIPT_BYTES: usize = 64 * 1024;
const MAX_SCRIPTS: usize = 32;
const MAX_TEXT: usize = 4096;
const MAX_CLASS: usize = 1024;
const DEADLINE: Duration = Duration::from_millis(100);
const ADAPTER: &str = include_str!("javascript/dom.js");

struct Entry {
    text: String,
    classes: String,
    button: bool,
    text_dirty: bool,
    class_dirty: bool,
}

// Persistent handles must be dropped before the context and runtime.
pub struct DocumentScripts {
    dispatch: Persistent<Function<'static>>,
    context: Context,
    runtime: Runtime,
    deadline: Arc<Mutex<Instant>>,
    entries: Rc<RefCell<HashMap<String, Entry>>>,
    timers: Rc<RefCell<Timers>>,
}

impl DocumentScripts {
    pub fn start(nodes: &mut [Node]) -> Result<Self, String> {
        let mut scripts = Vec::new();
        let mut entries = HashMap::new();
        collect(nodes, &mut scripts, &mut entries);
        if scripts.len() > MAX_SCRIPTS
            || scripts.iter().map(|script| script.len()).sum::<usize>() > MAX_SCRIPT_BYTES
        {
            return Err("Scripts JavaScript acima do limite.".into());
        }
        let entries = Rc::new(RefCell::new(entries));
        let timers = Rc::new(RefCell::new(Timers::default()));
        let runtime = Runtime::new().map_err(|error| error.to_string())?;
        runtime.set_memory_limit(32 * 1024 * 1024);
        runtime.set_max_stack_size(512 * 1024);
        let context = Context::full(&runtime).map_err(|error| error.to_string())?;
        let deadline = Arc::new(Mutex::new(Instant::now() + DEADLINE));
        let interrupt = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            interrupt
                .lock()
                .is_ok_and(|deadline| Instant::now() >= *deadline)
        })));
        let dispatch = context
            .with(|ctx| -> rquickjs::Result<_> {
                let read = entries.clone();
                let write = entries.clone();
                let schedule = timers.clone();
                let cancel = timers.clone();
                let adapter: Function = ctx.eval(ADAPTER)?;
                let dispatch: Function = adapter.call((
                    Function::new(ctx.clone(), move |id: String, property: String| {
                        let entries = read.borrow();
                        let entry = entries.get(&id)?;
                        match property.as_str() {
                            "text" => Some(entry.text.clone()),
                            "class" => Some(entry.classes.clone()),
                            _ => None,
                        }
                    })?,
                    Function::new(
                        ctx.clone(),
                        move |id: String, property: String, value: String| {
                            if let Some(entry) = write.borrow_mut().get_mut(&id) {
                                match property.as_str() {
                                    "text" if value.len() <= MAX_TEXT => {
                                        entry.text = value;
                                        entry.text_dirty = true;
                                    }
                                    "class" if value.len() <= MAX_CLASS => {
                                        entry.classes = value;
                                        entry.class_dirty = true;
                                    }
                                    _ => {}
                                }
                            }
                        },
                    )?,
                    Function::new(ctx.clone(), move |delay: u32| {
                        schedule.borrow_mut().schedule(delay, Instant::now())
                    })?,
                    Function::new(ctx.clone(), move |id: u32| cancel.borrow_mut().cancel(id))?,
                ))?;
                Ok(Persistent::save(&ctx, dispatch))
            })
            .map_err(|_| "Script inline interrompido ou inválido.".to_owned())?;
        let session = Self {
            dispatch,
            context,
            runtime,
            deadline,
            entries,
            timers,
        };
        for script in scripts {
            session.check_deadline()?;
            session
                .context
                .with(|ctx| ctx.eval::<(), _>(script.as_bytes()))
                .map_err(|_| "Script inline interrompido ou inválido.".to_owned())?;
            session.drain_jobs()?;
        }
        session.dispatch_event("DOMContentLoaded", "")?;
        session.drain_jobs()?;
        session.commit(nodes);
        Ok(session)
    }

    pub fn click(&self, nodes: &mut [Node], id: &str) -> Result<(), String> {
        if !valid_script_id(id)
            || !self
                .entries
                .borrow()
                .get(id)
                .is_some_and(|entry| entry.button)
        {
            return Err("Botão JavaScript indisponível.".into());
        }
        self.run_event(nodes, "click", id)
    }

    pub fn timer_delay_ms(&self) -> Option<u32> {
        self.timers.borrow().delay_ms(Instant::now())
    }

    pub fn run_timer(&self, nodes: &mut [Node]) -> Result<(), String> {
        self.run_due_timer(nodes, Instant::now())
    }

    fn run_due_timer(&self, nodes: &mut [Node], now: Instant) -> Result<(), String> {
        let due = self.timers.borrow_mut().take_due(now);
        if let Some(id) = due {
            self.run_event(nodes, "timer", &id.to_string())?;
        }
        Ok(())
    }

    fn run_event(&self, nodes: &mut [Node], kind: &str, argument: &str) -> Result<(), String> {
        *self.deadline.lock().map_err(|error| error.to_string())? = Instant::now() + DEADLINE;
        self.dispatch_event(kind, argument)?;
        self.drain_jobs()?;
        self.commit(nodes);
        Ok(())
    }

    fn dispatch_event(&self, kind: &str, id: &str) -> Result<(), String> {
        self.check_deadline()?;
        self.context
            .with(|ctx| {
                let dispatch = self.dispatch.clone().restore(&ctx)?;
                dispatch.call::<_, ()>((kind, id))
            })
            .map_err(|_| "Evento JavaScript interrompido ou inválido.".to_owned())
    }

    fn drain_jobs(&self) -> Result<(), String> {
        self.check_deadline()?;
        self.context.with(|ctx| {
            ctx.drain_jobs()
                .map_err(|_| "Microtarefa JavaScript interrompida ou inválida.".to_owned())
        })?;
        self.check_deadline()
    }

    fn check_deadline(&self) -> Result<(), String> {
        if self
            .deadline
            .lock()
            .is_ok_and(|deadline| Instant::now() < *deadline)
        {
            Ok(())
        } else {
            Err("JavaScript excedeu o prazo.".into())
        }
    }

    pub fn heap_bytes(&self) -> u64 {
        self.runtime.memory_usage().memory_used_size.max(0) as u64
    }

    fn commit(&self, nodes: &mut [Node]) {
        apply(nodes, &mut self.entries.borrow_mut());
        let mut current = HashMap::new();
        collect(nodes, &mut Vec::new(), &mut current);
        *self.entries.borrow_mut() = current;
    }
}

fn collect<'a>(
    nodes: &'a [Node],
    scripts: &mut Vec<&'a str>,
    entries: &mut HashMap<String, Entry>,
) {
    for node in nodes {
        let Node::Element {
            name,
            attrs,
            children,
        } = node
        else {
            continue;
        };
        if name == "script" {
            let standard = attr(attrs, "type").is_none_or(|kind| {
                matches!(
                    kind.trim().to_ascii_lowercase().as_str(),
                    "" | "text/javascript" | "application/javascript"
                )
            });
            if standard && attr(attrs, "src").is_none() {
                for child in children {
                    if let Node::Text(source) = child
                        && scripts.len() <= MAX_SCRIPTS
                    {
                        scripts.push(source);
                    }
                }
            }
            continue;
        }
        if matches!(name.as_str(), "template" | "style" | "link" | "meta") {
            continue;
        }
        if entries.len() < MAX_IDS
            && let Some(id) = attr(attrs, "id").filter(|id| valid_script_id(id))
        {
            let mut text = String::new();
            text_content(children, &mut text);
            entries.entry(id.to_owned()).or_insert_with(|| Entry {
                text,
                classes: attr(attrs, "class").map_or_else(String::new, |value| {
                    value[..value.floor_char_boundary(value.len().min(MAX_CLASS))].to_owned()
                }),
                button: name == "button"
                    && attr(attrs, "type").is_some_and(|kind| kind.eq_ignore_ascii_case("button"))
                    && attr(attrs, "disabled").is_none(),
                text_dirty: false,
                class_dirty: false,
            });
        }
        collect(children, scripts, entries);
    }
}

fn text_content(nodes: &[Node], text: &mut String) {
    for node in nodes {
        if text.len() >= MAX_TEXT {
            break;
        }
        match node {
            Node::Text(value) => {
                let end = value.floor_char_boundary(value.len().min(MAX_TEXT - text.len()));
                text.push_str(&value[..end]);
                if end < value.len() {
                    break;
                }
            }
            Node::Element { children, .. } => text_content(children, text),
        }
    }
}

fn apply(nodes: &mut [Node], entries: &mut HashMap<String, Entry>) {
    for node in nodes {
        let Node::Element {
            name,
            attrs,
            children,
        } = node
        else {
            continue;
        };
        if matches!(
            name.as_str(),
            "template" | "style" | "script" | "link" | "meta"
        ) {
            continue;
        }
        if let Some(entry) = attr(attrs, "id").and_then(|id| entries.remove(id)) {
            if entry.class_dirty {
                if let Some((_, classes)) = attrs.iter_mut().find(|(name, _)| name == "class") {
                    *classes = entry.classes;
                } else {
                    attrs.push(("class".into(), entry.classes));
                }
            }
            if entry.text_dirty {
                *children = vec![Node::Text(entry.text)];
                continue;
            }
        }
        apply(children, entries);
    }
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use apollo_engine::{parse, render_text};

    #[test]
    fn timeout_runs_once_with_arguments_and_drains_its_microtasks() {
        let mut nodes = parse(
            r#"
            <p id=result>aguardando</p>
            <script>
              const target = document.getElementById("result");
              const canceled = setTimeout(() => { target.textContent = "incorreto"; }, 50);
              clearTimeout(canceled);
              setTimeout((increment) => Promise.resolve().then(() => {
                target.textContent += increment;
              }), 1000, "-pronto");
            </script>
        "#,
        )
        .unwrap();
        let session = DocumentScripts::start(&mut nodes).unwrap();
        assert_eq!(render_text(&nodes), "aguardando");
        assert!(session.timer_delay_ms().is_some());
        let future = Instant::now() + Duration::from_secs(2);
        session.run_due_timer(&mut nodes, future).unwrap();
        assert_eq!(render_text(&nodes), "aguardando-pronto");
        session.run_due_timer(&mut nodes, future).unwrap();
        assert!(session.timer_delay_ms().is_none());
        assert_eq!(render_text(&nodes), "aguardando-pronto");
    }

    #[test]
    fn broken_timer_preserves_the_previous_dom() {
        let mut nodes = parse(
            r#"
            <p id=result>preservado</p>
            <script>
              setTimeout(() => {
                document.getElementById("result").textContent = "parcial";
                throw Error("falha");
              }, 10);
            </script>
        "#,
        )
        .unwrap();
        let session = DocumentScripts::start(&mut nodes).unwrap();
        assert!(
            session
                .run_due_timer(&mut nodes, Instant::now() + Duration::from_secs(1))
                .is_err()
        );
        assert_eq!(render_text(&nodes), "preservado");
    }

    #[test]
    fn inline_script_microtasks_run_before_the_next_script_and_ready_event() {
        let mut nodes = parse(r#"
            <p id=result>original</p>
            <script>
              const target = document.getElementById("result");
              Promise.resolve().then(() => { target.textContent = "primeira"; });
            </script>
            <script>
              if (target.textContent !== "primeira" || document.readyState !== "loading") throw Error("ordem");
              document.addEventListener("DOMContentLoaded", () => {
                if (document.readyState !== "interactive") throw Error("estado");
                target.textContent += "-pronta";
              });
            </script>
        "#).unwrap();
        DocumentScripts::start(&mut nodes).unwrap();
        assert_eq!(render_text(&nodes), "primeira-pronta");
    }

    #[test]
    fn ready_events_and_promise_callbacks_commit_css_changes_before_paint() {
        use apollo_engine::layout::{Color, Paint, layout};

        let mut nodes = parse(include_str!("../../fixtures/javascript-local.html")).unwrap();
        let session = DocumentScripts::start(&mut nodes).unwrap();
        let paint = |nodes: &[Node], label: &str, color: Color| {
            layout(nodes, 500, |word, _| word.len() as i32 * 5).commands.iter().any(|command| {
                matches!(command, Paint::Text { value, color: actual, .. } if value == label && *actual == color)
            })
        };
        assert!(paint(&nodes, "Cliques-0", Color(25, 63, 100)));
        session.click(&mut nodes, "counter").unwrap();
        assert!(paint(&nodes, "Cliques-1", Color(20, 100, 54)));
    }

    #[test]
    fn microtask_deadline_keeps_pending_changes_out_of_the_dom() {
        let mut nodes = parse(
            r#"
            <p id=result>preservado</p>
            <script>
              document.getElementById("result").textContent = "parcial";
              const again = () => Promise.resolve().then(again);
              Promise.resolve().then(again);
            </script>
        "#,
        )
        .unwrap();
        assert!(DocumentScripts::start(&mut nodes).is_err());
        assert_eq!(render_text(&nodes), "preservado");
    }

    #[test]
    fn inline_scripts_mutate_rust_nodes_and_order_click_listeners() {
        let mut nodes = parse(include_str!("../../fixtures/javascript-local.html")).unwrap();
        let session = DocumentScripts::start(&mut nodes).unwrap();
        for _ in 0..30 {
            session.click(&mut nodes, "counter").unwrap();
        }
        assert!(render_text(&nodes).contains("Cliques-30"));
    }

    #[test]
    fn page_has_no_native_io_and_scripts_with_src_or_module_are_ignored() {
        let mut nodes = parse(
            r#"
            <p id="result">original</p>
            <script src="/external.js">throw Error("external fallback");</script>
            <script type="module">throw Error("module");</script>
            <script>
              let names = ["fetch", "XMLHttpRequest", "require", "process", "Deno", "std", "os"];
              if (names.some(name => globalThis[name] !== undefined)) throw Error("native API");
              if (document.getElementById("missing") !== null) throw Error("unexpected element");
              document.getElementById("result").textContent = "<p>literal</p>";
            </script>
        "#,
        )
        .unwrap();
        DocumentScripts::start(&mut nodes).unwrap();
        assert_eq!(render_text(&nodes), "<p>literal</p>");
    }

    #[test]
    fn interrupt_and_heap_limits_keep_the_original_document() {
        for source in ["while (true) {}", "new ArrayBuffer(40 * 1024 * 1024)"] {
            let mut nodes = parse(&format!(
                "<p id=result>preservado</p><script>document.getElementById('result').textContent='parcial'; {source}</script>"
            )).unwrap();
            assert!(DocumentScripts::start(&mut nodes).is_err());
            assert_eq!(render_text(&nodes), "preservado");
        }
    }

    #[test]
    fn a_failed_click_leaves_previous_dom_unmodified() {
        let mut nodes = parse(
            r#"
            <p id=result>preservado</p>
            <button id=run type=button>Rodar</button>
            <script>
              document.getElementById("run").onclick = () => {
                document.getElementById("result").textContent = "parcial";
                throw Error("stop");
              };
            </script>
        "#,
        )
        .unwrap();
        let session = DocumentScripts::start(&mut nodes).unwrap();
        assert!(session.click(&mut nodes, "run").is_err());
        let text = render_text(&nodes);
        assert!(text.contains("preservado"));
        assert!(!text.contains("parcial"));
    }
}
