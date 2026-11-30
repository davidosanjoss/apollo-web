mod document;
mod scripts;
use document::Document;
mod timers;

use apollo_engine::{Node, layout::forms::valid_script_id};
use rquickjs::{Context, Function, Persistent, Runtime};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use timers::Timers;

const DEADLINE: Duration = Duration::from_millis(100);
const ADAPTER: &str = include_str!("javascript/dom.js");

// Persistent handles must be dropped before the context and runtime.
pub struct DocumentScripts {
    dispatch: Persistent<Function<'static>>,
    context: Context,
    runtime: Runtime,
    deadline: Arc<Mutex<Instant>>,
    document: Rc<RefCell<Document>>,
    timers: Rc<RefCell<Timers>>,
}

impl DocumentScripts {
    pub fn start(
        nodes: &mut [Node],
        base: Option<&str>,
        fetched: &[crate::subresources::Fetched],
    ) -> Result<Self, String> {
        let scripts = scripts::Scripts::collect(nodes, base, fetched)?;
        let document = Rc::new(RefCell::new(Document::new(nodes)));
        let timers = Rc::new(RefCell::new(Timers::default()));
        let runtime = Runtime::new().map_err(|error| error.to_string())?;
        runtime.set_memory_limit(32 * 1024 * 1024);
        runtime.set_max_stack_size(512 * 1024);
        scripts.install(&runtime, None);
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
                let read = document.clone();
                let write = document.clone();
                let lookup = document.clone();
                let select = document.clone();
                let schedule = timers.clone();
                let cancel = timers.clone();
                let adapter: Function = ctx.eval(ADAPTER)?;
                let dispatch: Function = adapter.call((
                    Function::new(ctx.clone(), move |handle: u32, property: String| {
                        read.borrow().read(handle, &property)
                    })?,
                    Function::new(
                        ctx.clone(),
                        move |handle: u32, property: String, value: String| {
                            write.borrow_mut().write(handle, &property, value);
                        },
                    )?,
                    Function::new(ctx.clone(), move |id: String| lookup.borrow().id(&id))?,
                    Function::new(ctx.clone(), move |selector: String| {
                        select.borrow().select(&selector)
                    })?,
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
            document,
            timers,
        };
        for script in &scripts.classic {
            session.check_deadline()?;
            session
                .context
                .with(|ctx| ctx.eval::<(), _>(script.as_bytes()))
                .map_err(|_| "Script inline interrompido ou inválido.".to_owned())?;
            session.drain_jobs()?;
        }
        for module in &scripts.modules {
            use rquickjs::{Module, Value};
            session.check_deadline()?;
            session
                .context
                .with(|ctx| {
                    let promise = match module {
                        scripts::ModuleRoot::Inline(name, source) => {
                            Module::evaluate(ctx, name.as_str(), source.as_str())?
                        }
                        scripts::ModuleRoot::External(name) => Module::import(&ctx, name.as_str())?,
                    };
                    promise.finish::<Value<'_>>().map(|_| ())
                })
                .map_err(|_| {
                    "Módulo JavaScript interrompido, inválido ou fora dos recursos autorizados."
                        .to_owned()
                })?;
            session.drain_jobs()?;
        }
        session.dispatch_event("DOMContentLoaded", "")?;
        session.drain_jobs()?;
        session.commit(nodes);
        Ok(session)
    }

    pub fn click(&self, nodes: &mut [Node], id: &str) -> Result<(), String> {
        let document = self.document.borrow();
        let handle = document.id(id);
        if !valid_script_id(id) || !handle.is_some_and(|handle| document.button(handle)) {
            return Err("Botão JavaScript indisponível.".into());
        }
        drop(document);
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
        self.document.borrow_mut().commit(nodes);
    }
}

pub(crate) fn missing_modules(
    input: &crate::subresources::RenderInput,
) -> Result<Vec<String>, String> {
    let nodes = apollo_engine::parse(&input.html).map_err(|error| error.to_string())?;
    scripts::Scripts::collect(&nodes, input.script_base.as_deref(), &input.fetched)?.missing()
}

#[cfg(test)]
mod tests {
    use super::*;
    use apollo_engine::{parse, render_text};

    #[test]
    fn selectors_match_idless_elements_and_keep_detached_identity() {
        let mut nodes = parse(r##"
            <div id=menu><span class=message>inicial</span><span class=message>segunda</span></div>
            <p id=result>original</p>
            <script>
              const one = document.querySelector("#menu > .message:first-child");
              const all = document.querySelectorAll("#menu > span, .message");
              if (all.length !== 2 || all[0] !== one || all[1].textContent !== "segunda") throw Error("ordem");
              if (document.querySelector(".perdida") !== null || document.querySelectorAll(".perdida").length !== 0) throw Error("vazio");
              try { document.querySelector("div,"); throw Error("inválido aceito"); }
              catch (error) { if (!(error instanceof SyntaxError)) throw error; }
              one.className = "matched";
              if (document.querySelector(".matched") !== one) throw Error("mutação");
              document.getElementById("menu").textContent = "removido";
              if (one.isConnected || document.querySelectorAll("#menu > span").length !== 0) throw Error("referência reciclada");
              one.textContent = "ignorado";
              document.getElementById("result").textContent = "ok";
            </script>
        "##).unwrap();
        DocumentScripts::start(&mut nodes, None, &[]).unwrap();
        assert_eq!(render_text(&nodes), "removido\nok");
    }

    #[test]
    fn loads_classic_script_and_module_graph_from_approved_sources() {
        use crate::subresources::{Fetched, RenderInput};
        use apollo_engine::layout::assets::{Resource, ResourceKind};
        let asset = |href: &str, body: &str| Fetched {
            resource: Resource {
                kind: ResourceKind::Script,
                href: href.into(),
            },
            body: body.as_bytes().to_vec(),
        };
        let mut input = RenderInput::new(
            r#"
            <p class=status>original</p>
            <script src="./classic.js"></script>
            <script type=module src="./lib/root.js"></script>
        "#
            .into(),
        );
        input.script_base = Some("http://127.0.0.1:7878/site/page.html".into());
        input.fetched = vec![
            asset(
                "./classic.js",
                "document.querySelector('.status').textContent = 'clássico';",
            ),
            asset(
                "./lib/root.js",
                "import { label } from './child.js'; document.querySelector('.status').textContent += ':' + label;",
            ),
        ];
        assert_eq!(
            missing_modules(&input).unwrap(),
            ["http://127.0.0.1:7878/site/lib/child.js"]
        );
        input.fetched.push(asset(
            "./lib/child.js",
            "export { label } from '../word.js';",
        ));
        assert_eq!(
            missing_modules(&input).unwrap(),
            ["http://127.0.0.1:7878/site/word.js"]
        );
        input
            .fetched
            .push(asset("./word.js", "export const label = 'módulo';"));
        assert!(missing_modules(&input).unwrap().is_empty());
        let mut nodes = parse(&input.html).unwrap();
        DocumentScripts::start(&mut nodes, input.script_base.as_deref(), &input.fetched).unwrap();
        assert_eq!(render_text(&nodes), "clássico:módulo");
    }

    #[test]
    fn module_planner_rejects_cross_origin_imports() {
        let mut input = crate::subresources::RenderInput::new(
            r#"<script type=module>import "http://127.0.0.1:8888/blocked.js";</script>"#.into(),
        );
        input.script_base = Some("http://127.0.0.1:7878/index.html".into());
        assert!(missing_modules(&input).unwrap().is_empty());
        let mut nodes = parse(&input.html).unwrap();
        assert!(DocumentScripts::start(&mut nodes, input.script_base.as_deref(), &[]).is_err());
    }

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
        let session = DocumentScripts::start(&mut nodes, None, &[]).unwrap();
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
        let session = DocumentScripts::start(&mut nodes, None, &[]).unwrap();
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
        DocumentScripts::start(&mut nodes, None, &[]).unwrap();
        assert_eq!(render_text(&nodes), "primeira-pronta");
    }

    #[test]
    fn ready_events_and_promise_callbacks_commit_css_changes_before_paint() {
        use apollo_engine::layout::{Color, Paint, layout};

        let mut nodes = parse(include_str!("../../fixtures/javascript-local.html")).unwrap();
        let session = DocumentScripts::start(&mut nodes, None, &[]).unwrap();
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
        assert!(DocumentScripts::start(&mut nodes, None, &[]).is_err());
        assert_eq!(render_text(&nodes), "preservado");
    }

    #[test]
    fn inline_scripts_mutate_rust_nodes_and_order_click_listeners() {
        let mut nodes = parse(include_str!("../../fixtures/javascript-local.html")).unwrap();
        let session = DocumentScripts::start(&mut nodes, None, &[]).unwrap();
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
        DocumentScripts::start(&mut nodes, None, &[]).unwrap();
        assert_eq!(render_text(&nodes), "<p>literal</p>");
    }

    #[test]
    fn interrupt_and_heap_limits_keep_the_original_document() {
        for source in ["while (true) {}", "new ArrayBuffer(40 * 1024 * 1024)"] {
            let mut nodes = parse(&format!(
                "<p id=result>preservado</p><script>document.getElementById('result').textContent='parcial'; {source}</script>"
            )).unwrap();
            assert!(DocumentScripts::start(&mut nodes, None, &[]).is_err());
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
        let session = DocumentScripts::start(&mut nodes, None, &[]).unwrap();
        assert!(session.click(&mut nodes, "run").is_err());
        let text = render_text(&nodes);
        assert!(text.contains("preservado"));
        assert!(!text.contains("parcial"));
    }
}
