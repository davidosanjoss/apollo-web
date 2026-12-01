use super::*;
use apollo_engine::{layout::layout_with_assets, parse, render_text};

fn start(html: &str) -> (Vec<Node>, DocumentScripts) {
    let mut nodes = parse(html).unwrap();
    let session =
        DocumentScripts::start(&mut nodes, None, &[], &config(), Some(test_layout())).unwrap();
    (nodes, session)
}

fn config() -> Config {
    Config {
        width: 800,
        height: 600,
        ..Config::default()
    }
}

fn test_layout() -> LayoutHook {
    Box::new(|nodes: &[Node]| {
        let assets = apollo_engine::layout::assets::Assets {
            scripting: true,
            ..Default::default()
        };
        let page = layout_with_assets(nodes, assets, 800, |word, _, _| word.len() as i32 * 8);
        (page.boxes, page.height)
    })
}

fn render(session: &DocumentScripts, nodes: &[Node]) {
    let assets = apollo_engine::layout::assets::Assets {
        scripting: true,
        ..Default::default()
    };
    let page = layout_with_assets(nodes, assets, 800, |word, _, _| word.len() as i32 * 8);
    session.set_geometry(nodes, &page.boxes, page.height);
}

#[test]
fn selectors_match_idless_elements_and_keep_detached_identity() {
    let (nodes, session) = start(
        r##"
        <div id=menu><span class=message>inicial</span><span class=message>segunda</span></div>
        <p id=result>original</p>
        <script>
          const one = document.querySelector("#menu > .message:first-child");
          const all = document.querySelectorAll("#menu > span, .message");
          if (all.length !== 2 || all[0] !== one || all[1].textContent !== "segunda") throw Error("ordem");
          if (document.querySelector(".perdida") !== null || document.querySelectorAll(".perdida").length !== 0) throw Error("vazio");
          try { document.querySelector("div,"); throw Error("inválido aceito"); }
          catch (error) { if (error.name !== "SyntaxError") throw error; }
          one.className = "matched";
          if (document.querySelector(".matched") !== one) throw Error("mutação");
          document.getElementById("menu").textContent = "removido";
          if (one.isConnected || document.querySelectorAll("#menu > span").length !== 0) throw Error("referência reciclada");
          one.textContent = "ignorado";
          document.getElementById("result").textContent = "ok";
        </script>
    "##,
    );
    assert_eq!(session.take_effects().errors, Vec::<String>::new());
    assert_eq!(render_text(&nodes), "removido\nok");
}

#[test]
fn dom_api_builds_trees_like_libraries_do() {
    let (nodes, session) = start(
        r#"
        <ul id=lista></ul><p id=saida></p>
        <script>
          const list = document.getElementById("lista");
          const fragment = document.createDocumentFragment();
          for (const word of ["um", "dois", "três"]) {
            const item = document.createElement("li");
            item.dataset.word = word;
            item.classList.add("item", "novo");
            item.appendChild(document.createTextNode(word));
            fragment.appendChild(item);
          }
          list.appendChild(fragment);
          list.insertAdjacentHTML("afterbegin", "<li class=item data-word=zero>zero</li>");
          list.lastElementChild.remove();
          const second = list.children[1];
          second.classList.toggle("novo");
          second.style.color = "red";
          second.setAttribute("aria-label", "segundo");
          const words = Array.from(list.querySelectorAll("li[data-word]")).map((item) => item.dataset.word);
          const marked = list.querySelectorAll(".item.novo").length;
          const closest = second.firstChild.parentNode.closest("ul") === list;
          document.getElementById("saida").textContent =
            words.join(",") + "|" + marked + "|" + second.getAttribute("style") + "|" + closest + "|" + list.childElementCount;
        </script>
    "#,
    );
    assert_eq!(session.take_effects().errors, Vec::<String>::new());
    assert!(
        render_text(&nodes).ends_with("zero,um,dois|1|color: red|true|3"),
        "{}",
        render_text(&nodes)
    );
}

#[test]
fn listeners_bubble_and_prevent_default_keeps_links() {
    let (mut nodes, session) = start(
        r#"
        <div id=caixa><a id=link href="/destino"><span id=alvo>Clique</span></a></div>
        <p id=log>-</p>
        <script>
          const log = (text) => document.getElementById("log").textContent += text;
          document.getElementById("caixa").addEventListener("click", () => log("caixa"), true);
          document.getElementById("alvo").addEventListener("click", (event) => log("alvo:" + event.eventPhase));
          document.getElementById("link").onclick = () => log("link");
          document.addEventListener("click", (event) => { log("doc"); if (window.bloquear) event.preventDefault(); });
        </script>
    "#,
    );
    render(&session, &nodes);
    let (changed, href) = session.click(&mut nodes, 4, 4).unwrap();
    assert!(changed);
    assert_eq!(href.as_deref(), Some("http://127.0.0.1/destino"));
    assert!(
        render_text(&nodes).ends_with("-caixaalvo:2linkdoc"),
        "{}",
        render_text(&nodes)
    );
    session
        .context
        .with(|ctx| ctx.eval::<(), _>("window.bloquear = true"))
        .unwrap();
    render(&session, &nodes);
    assert_eq!(session.click(&mut nodes, 4, 4).unwrap().1, None);
}

#[test]
fn timers_intervals_and_animation_frames_fire_in_order() {
    let (mut nodes, session) = start(
        r#"
        <p id=result>aguardando</p>
        <script>
          const target = document.getElementById("result");
          const canceled = setTimeout(() => { target.textContent = "incorreto"; }, 50);
          clearTimeout(canceled);
          setTimeout((increment) => Promise.resolve().then(() => { target.textContent += increment; }), 1000, "-pronto");
          let ticks = 0;
          const interval = setInterval(() => { if (++ticks === 2) clearInterval(interval); }, 20);
          requestAnimationFrame((time) => { if (typeof time === "number") target.textContent += "-quadro"; });
          setTimeout(() => { target.textContent += "-" + ticks; }, 1500);
        </script>
    "#,
    );
    assert_eq!(render_text(&nodes), "aguardando");
    for step in 1..=40 {
        session
            .run_due_timers(
                &mut nodes,
                Instant::now() + Duration::from_millis(step * 50),
            )
            .unwrap();
    }
    assert_eq!(render_text(&nodes), "aguardando-quadro-pronto-2");
    assert!(session.timer_delay_ms().is_none());
}

#[test]
fn script_errors_are_reported_and_the_page_goes_on() {
    let (nodes, session) = start(
        r#"
        <p id=result>original</p>
        <script>document.getElementById("result").textContent = "parcial"; undefinedFunction();</script>
        <script>while (true) {}</script>
        <script>Promise.reject(new Error("rejeitada"));</script>
        <script>document.getElementById("result").textContent += "-continuou";</script>
    "#,
    );
    let errors = session.take_effects().errors;
    assert!(
        errors
            .iter()
            .any(|error| error.contains("undefinedFunction")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|error| error.contains("rejeitada")),
        "{errors:?}"
    );
    assert!(errors.len() >= 3, "{errors:?}");
    assert_eq!(render_text(&nodes), "parcial-continuou");
}

#[test]
fn heap_exhaustion_stops_the_session() {
    let mut nodes = parse(
        "<p>x</p><script>const keep = []; for (;;) keep.push(new ArrayBuffer(16 << 20));</script>",
    )
    .unwrap();
    assert!(DocumentScripts::start(&mut nodes, None, &[], &config(), None).is_err());
}

#[test]
fn page_has_no_native_io_but_queues_requests_for_the_browser() {
    let (nodes, session) = start(
        r#"
        <p id="result">original</p><p id="lib"></p>
        <script>
          let names = ["require", "process", "Deno", "std", "os"];
          if (names.some(name => globalThis[name] !== undefined)) throw Error("native API");
          fetch("/api/dados?x=1", { method: "POST", body: "a=1", headers: { "X-Teste": "1" } })
            .then((response) => response.json())
            .then((data) => { document.getElementById("result").textContent = data.valor; });
          const script = document.createElement("script");
          script.src = "https://cdn.example/lib.js";
          script.onload = () => { document.getElementById("lib").textContent = window.libCarregada; };
          document.head.appendChild(script);
          const image = new Image();
          image.src = "/foto.jpg";
          document.body.appendChild(image);
          document.cookie = "consentimento=sim; max-age=3600";
          localStorage.setItem("visto", "1");
          history.pushState({}, "", "/nova");
        </script>
    "#,
    );
    let mut nodes = nodes;
    let effects = session.take_effects();
    assert_eq!(effects.errors, Vec::<String>::new());
    let kinds: Vec<_> = effects
        .requests
        .iter()
        .map(|request| (request.kind, request.url.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            (RequestKind::Fetch, "http://127.0.0.1/api/dados?x=1"),
            (RequestKind::Script, "https://cdn.example/lib.js"),
            (RequestKind::Image, "http://127.0.0.1/foto.jpg"),
        ]
    );
    assert_eq!(effects.requests[0].method, "POST");
    assert_eq!(effects.requests[0].body.as_deref(), Some("a=1"));
    assert_eq!(effects.requests[2].key.as_deref(), Some("/foto.jpg"));
    assert_eq!(effects.cookies, ["consentimento=sim; max-age=3600"]);
    assert_eq!(
        effects.storage,
        [StorageWrite::Set("visto".into(), "1".into())]
    );
    assert_eq!(effects.url.as_deref(), Some("http://127.0.0.1/nova"));
    let response = |id: u32, body: &str| NetResponse {
        id,
        status: 200,
        url: String::new(),
        body: body.as_bytes().to_vec(),
        ..NetResponse::default()
    };
    session
        .respond(
            &mut nodes,
            &[
                response(1, r#"{"valor":"dados"}"#),
                response(2, "window.libCarregada = 'sim';"),
            ],
        )
        .unwrap();
    assert_eq!(render_text(&nodes), "dados\nsim");
}

#[test]
fn geometry_and_intersection_observers_follow_layout_and_scroll() {
    let (mut nodes, session) = start(
        r#"
        <div style="height: 2000px">topo</div>
        <img id=foto class=lazy data-src="/foto.jpg" width=100 height=80>
        <script>
          const image = document.getElementById("foto");
          window.visto = [];
          new IntersectionObserver((entries) => {
            for (const entry of entries) window.visto.push(entry.isIntersecting);
            if (entries.some((entry) => entry.isIntersecting)) image.src = image.dataset.src;
          }).observe(image);
          window.medida = document.querySelector("div").getBoundingClientRect().height;
        </script>
    "#,
    );
    render(&session, &nodes);
    session.observe(&mut nodes).unwrap();
    assert!(session.take_effects().requests.is_empty());
    session.scroll(&mut nodes, 1800).unwrap();
    render(&session, &nodes);
    session.observe(&mut nodes).unwrap();
    let effects = session.take_effects();
    assert_eq!(effects.requests.len(), 1, "{:?}", effects.errors);
    assert_eq!(effects.requests[0].key.as_deref(), Some("/foto.jpg"));
    let seen: String = session
        .context
        .with(|ctx| ctx.eval("JSON.stringify(window.visto)"))
        .unwrap();
    let height: i32 = session
        .context
        .with(|ctx| ctx.eval("window.medida"))
        .unwrap();
    assert_eq!(seen, "[false,true]");
    assert_eq!(height, 2000);
}

#[test]
fn mutation_observers_receive_records_after_the_task() {
    let (nodes, session) = start(
        r#"
        <div id=alvo></div><p id=log></p>
        <script>
          const target = document.getElementById("alvo");
          new MutationObserver((records) => {
            document.getElementById("log").textContent = records.map((record) => record.type + ":" + (record.attributeName ?? record.addedNodes.length)).join(",");
          }).observe(target, { childList: true, attributes: true, subtree: true });
          target.appendChild(document.createElement("span"));
          target.setAttribute("data-x", "1");
          target.firstChild.className = "dentro";
        </script>
    "#,
    );
    assert_eq!(
        render_text(&nodes),
        "childList:1,attributes:data-x,attributes:class"
    );
    assert!(session.take_effects().errors.is_empty());
}

#[test]
fn classic_scripts_run_blocking_then_defer_then_async_with_current_script() {
    use crate::subresources::Fetched;
    use apollo_engine::layout::assets::{Resource, ResourceKind};
    let asset = |href: &str, body: &str| Fetched {
        resource: Resource {
            kind: ResourceKind::Script,
            href: href.into(),
        },
        body: body.as_bytes().to_vec(),
    };
    let mut nodes = parse(
        r#"<p id=ordem></p>
        <script async src="/a.js"></script>
        <script defer src="/d.js"></script>
        <script src="/b.js" data-nome=b></script>
        <script>document.getElementById("ordem").textContent += "i";</script>"#,
    )
    .unwrap();
    let fetched = [
        asset(
            "/a.js",
            "document.getElementById('ordem').textContent += 'a';",
        ),
        asset(
            "/d.js",
            "document.getElementById('ordem').textContent += 'd';",
        ),
        asset(
            "/b.js",
            "document.getElementById('ordem').textContent += document.currentScript.dataset.nome;",
        ),
    ];
    let session = DocumentScripts::start(
        &mut nodes,
        Some("https://exemplo.com.br/pagina"),
        &fetched,
        &config(),
        None,
    )
    .unwrap();
    assert_eq!(session.take_effects().errors, Vec::<String>::new());
    assert_eq!(render_text(&nodes), "bida");
}

#[test]
fn loads_module_graph_from_approved_sources() {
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
    DocumentScripts::start(
        &mut nodes,
        input.script_base.as_deref(),
        &input.fetched,
        &config(),
        None,
    )
    .unwrap();
    assert_eq!(render_text(&nodes), "clássico:módulo");
}

#[test]
fn module_planner_lists_imports_and_never_runs_unfetched_ones() {
    let mut input = crate::subresources::RenderInput::new(
        r#"<script type=module>import "http://127.0.0.1:8888/blocked.js"; document.body.textContent = "x";</script><p>y</p>"#.into(),
    );
    input.script_base = Some("http://127.0.0.1:7878/index.html".into());
    // The browser process decides what to fetch (here, loopback mode keeps
    // the page origin); a module it did not deliver fails to load.
    assert_eq!(
        missing_modules(&input).unwrap(),
        ["http://127.0.0.1:8888/blocked.js"]
    );
    let mut nodes = parse(&input.html).unwrap();
    let session = DocumentScripts::start(
        &mut nodes,
        input.script_base.as_deref(),
        &[],
        &config(),
        None,
    )
    .unwrap();
    assert!(!session.take_effects().errors.is_empty());
    assert_eq!(render_text(&nodes), "y");
}

#[test]
fn local_counter_fixture_counts_clicks() {
    let (mut nodes, session) = start(include_str!("../../../fixtures/javascript-local.html"));
    for _ in 0..30 {
        session.click_id(&mut nodes, "counter").unwrap();
    }
    assert!(render_text(&nodes).contains("Cliques-30"));
}

#[test]
fn ready_events_and_promise_callbacks_commit_css_changes_before_paint() {
    use apollo_engine::layout::{Color, Paint, layout};
    let (mut nodes, session) = start(include_str!("../../../fixtures/javascript-local.html"));
    let paint = |nodes: &[Node], label: &str, color: Color| {
        layout(nodes, 500, |word, _| word.len() as i32 * 5).commands.iter().any(|command| {
            matches!(command, Paint::Text { value, color: actual, .. } if value == label && *actual == color)
        })
    };
    assert!(paint(&nodes, "Cliques-0", Color(25, 63, 100)));
    session.click_id(&mut nodes, "counter").unwrap();
    assert!(paint(&nodes, "Cliques-1", Color(20, 100, 54)));
}

#[test]
fn promise_polyfills_that_use_queue_microtask_do_not_loop() {
    let (nodes, session) = start(
        r#"
        <p id=r>-</p>
        <script>
          const Native = Promise;
          // Like core-js: a promise whose callbacks run through queueMicrotask.
          window.Promise = function (executor) { return new Native(executor); };
          window.Promise.resolve = (value) => ({ then(callback) { queueMicrotask(() => callback(value)); } });
          queueMicrotask(() => { document.getElementById("r").textContent = "ok"; });
          new MutationObserver(() => {}).observe(document.body, { childList: true });
          document.body.appendChild(document.createElement("i"));
        </script>
    "#,
    );
    assert_eq!(session.take_effects().errors, Vec::<String>::new());
    assert_eq!(render_text(&nodes), "ok");
}

#[test]
fn crypto_uses_system_entropy_and_real_digests() {
    let (nodes, session) = start(
        r#"
        <p id=result></p>
        <script>
            const out = document.getElementById("result");
            const a = crypto.getRandomValues(new Uint8Array(32));
            const b = crypto.getRandomValues(new Uint32Array(8));
            const uuid = crypto.randomUUID();
            const distinct = a.some((byte) => byte !== 0) && b.some((word) => word !== 0);
            const shape = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(uuid);
            const hex = (buffer) => Array.from(new Uint8Array(buffer), (byte) => byte.toString(16).padStart(2, "0")).join("");
            Promise.all([
                crypto.subtle.digest("SHA-256", new TextEncoder().encode("abc")),
                crypto.subtle.digest({ name: "SHA-512" }, new TextEncoder().encode("abc").buffer),
                crypto.subtle.digest("SHA-1", new Uint8Array(1)).catch((error) => error.name),
            ]).then(([sha256, sha512, sha1]) => {
                out.textContent = [distinct, shape, hex(sha256), hex(sha512).slice(0, 32), sha1].join(" ");
            });
        </script>
    "#,
    );
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        render_text(&nodes),
        "true true ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad \
         ddaf35a193617abacc417349ae204131 NotSupportedError"
    );
}

#[test]
fn not_pseudo_class_excludes_matching_compounds() {
    let (nodes, session) = start(
        r#"
        <div itemprop=image><meta itemprop=datePublished content=a></div>
        <div itemprop=other><meta itemprop=datePublished content=b></div>
        <p class="x y">1</p><p class=x>2</p><p>3</p>
        <span id=result></span>
        <script>
            const meta = document.querySelectorAll(':not([itemprop="image"]):not([itemprop="video"]) > meta[itemprop="datePublished"]');
            const plain = document.querySelectorAll("p:not(.y, #nothing)");
            document.getElementById("result").textContent =
                [...meta].map((m) => m.getAttribute("content")).join("") + [...plain].map((p) => p.textContent).join("");
        </script>
    "#,
    );
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    assert!(
        render_text(&nodes).ends_with("b23"),
        "{}",
        render_text(&nodes)
    );
}

#[test]
fn frames_act_as_cross_origin_frames_that_never_load() {
    let (mut nodes, session) = start(
        r#"
        <span id=result></span>
        <script>
            const frame = document.createElement("iframe");
            frame.src = "https://login.example/check";
            const out = document.getElementById("result");
            out.textContent = String(frame.contentWindow);
            frame.onload = () => {
                frame.contentWindow.postMessage({ ping: 1 }, "*");
                out.textContent += " " + (frame.contentWindow.parent === window) + " " + frame.contentDocument;
            };
            document.body.appendChild(frame);
        </script>
    "#,
    );
    session.take_effects();
    session
        .run_due_timers(&mut nodes, Instant::now() + Duration::from_millis(50))
        .unwrap();
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(render_text(&nodes), "null true null");
}

#[test]
fn unbound_event_target_methods_act_on_the_window() {
    let (nodes, session) = start(
        r#"
        <span id=result></span>
        <script>
            const add = window.addEventListener;
            const dispatch = window.dispatchEvent;
            add("ping", () => { document.getElementById("result").textContent = "recebido"; });
            dispatch(new Event("ping"));
        </script>
    "#,
    );
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(render_text(&nodes), "recebido");
}

#[test]
fn base64_round_trips_latin1_and_refuses_wider_text() {
    let (nodes, session) = start(
        r#"
        <span id=result></span>
        <script>
            const big = "éa".repeat(200000);
            let wide = "ok";
            try { btoa("€"); } catch (error) { wide = error.name; }
            let bad = "ok";
            try { atob("abcde"); } catch (error) { bad = error.name; }
            document.getElementById("result").textContent =
                [btoa("Olá"), atob(" T2zh "), atob(btoa(big)) === big, wide, bad].join(" ");
        </script>
    "#,
    );
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        render_text(&nodes),
        "T2zh Olá true InvalidCharacterError InvalidCharacterError"
    );
}

#[test]
fn canvas_2d_draws_into_a_bitmap_for_layout() {
    let (nodes, session) = start(
        r#"
        <canvas id=chart width=40 height=20></canvas>
        <span id=result></span>
        <script>
            const canvas = document.getElementById("chart");
            const context = canvas.getContext("2d");
            context.fillStyle = "rgb(255, 0, 0)";
            context.fillRect(0, 0, 20, 20);
            context.translate(20, 0);
            context.fillStyle = "blue";
            context.beginPath();
            context.arc(10, 10, 8, 0, Math.PI * 2);
            context.fill();
            context.clearRect(-20, 0, 2, 2);
            const pixel = (x, y) => Array.from(context.getImageData(x, y, 1, 1).data).join(",");
            document.getElementById("result").textContent = [
                pixel(5, 5), pixel(30, 10), pixel(1, 1), pixel(39, 0),
                canvas.toDataURL().startsWith("data:image/png;base64,"),
                String(canvas.getContext("webgl")), context === canvas.getContext("2d"),
            ].join(" ");
        </script>
    "#,
    );
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    assert!(
        render_text(&nodes).ends_with("255,0,0,255 0,0,255,255 0,0,0,0 0,0,0,0 true null true"),
        "{}",
        render_text(&nodes)
    );
    let canvases = session.take_canvases();
    assert_eq!(canvases.len(), 1);
    assert_eq!((canvases[0].1.width, canvases[0].1.height), (40, 20));
    let html = format!("{nodes:?}");
    assert!(html.contains("\\u{1}canvas"), "{html}");
}

#[test]
fn workers_run_in_their_own_scope_and_exchange_cloned_messages() {
    let (mut nodes, session) = start(
        r#"
        <span id=result></span>
        <script>
            const code = `
                var hidden = typeof window + "," + typeof document + "," + (self === globalThis);
                onmessage = (event) => {
                    const { numbers, when, map } = event.data;
                    postMessage({ sum: numbers.reduce((a, b) => a + b, 0), kind: numbers.constructor.name,
                        year: when.getFullYear(), size: map.size, hidden });
                };`;
            const worker = new Worker(URL.createObjectURL(new Blob([code], { type: "text/javascript" })));
            worker.onmessage = (event) => {
                const data = event.data;
                document.getElementById("result").textContent =
                    [data.sum, data.kind, data.year, data.size, data.hidden, typeof hidden].join(" ");
                worker.terminate();
            };
            worker.postMessage({ numbers: new Float64Array([1, 2, 3.5]), when: new Date(2020, 1, 1), map: new Map([[1, 2]]) });
            let cloneError = "";
            try { structuredClone({ f() {} }); } catch (error) { cloneError = error.name; }
            document.body.setAttribute("data-clone", cloneError);
        </script>
    "#,
    );
    for step in 1..=5 {
        session
            .run_due_timers(
                &mut nodes,
                Instant::now() + Duration::from_millis(step * 10),
            )
            .unwrap();
    }
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        render_text(&nodes),
        "6.5 Float64Array 2020 1 undefined,undefined,true undefined"
    );
    assert!(format!("{nodes:?}").contains("DataCloneError"));
}

#[test]
fn websocket_events_reach_the_page_once() {
    let (mut nodes, session) = start(
        r#"
        <span id=result></span>
        <script>
            const out = document.getElementById("result");
            const socket = new WebSocket("wss://example.com/live", "chat");
            socket.onopen = () => { out.textContent += "[open " + socket.protocol + "]"; socket.send("oi"); };
            socket.onmessage = (event) => { out.textContent += "[" + event.data + "]"; };
            socket.onclose = (event) => { out.textContent += "[close " + event.code + "]"; };
        </script>
    "#,
    );
    let effects = session.take_effects();
    assert!(
        matches!(&effects.sockets[..], [SocketCommand::Open { id: 1, url, protocols }] if url == "wss://example.com/live" && protocols == &["chat"])
    );
    session
        .socket_events(
            &mut nodes,
            &[
                SocketEvent::Open {
                    id: 1,
                    protocol: "chat".into(),
                },
                SocketEvent::Text {
                    id: 1,
                    data: "a".into(),
                },
                SocketEvent::Close {
                    id: 1,
                    code: 1000,
                    reason: String::new(),
                    clean: true,
                },
            ],
        )
        .unwrap();
    assert_eq!(render_text(&nodes), "[open chat][a][close 1000]");
    assert!(
        matches!(&session.take_effects().sockets[..], [SocketCommand::Text { data, .. }] if data == "oi")
    );
}

#[test]
fn message_handlers_run_once_per_message() {
    let (mut nodes, session) = start(
        r#"
        <span id=result></span>
        <script>
            const out = document.getElementById("result");
            const code = `
                self.addEventListener("message", () => postMessage("L"));
                self.onmessage = () => postMessage("P");
                onmessage = () => postMessage("never");`;
            const worker = new Worker("data:text/javascript," + encodeURIComponent(code));
            worker.onmessage = (event) => { out.textContent += event.data; };
            worker.addEventListener("message", () => { out.textContent += "+"; });
            worker.postMessage(1);
            const channel = new MessageChannel();
            channel.port2.onmessage = (event) => { out.textContent += "C" + event.data; };
            channel.port1.postMessage(7);
        </script>
    "#,
    );
    for step in 1..=6 {
        session
            .run_due_timers(
                &mut nodes,
                Instant::now() + Duration::from_millis(step * 10),
            )
            .unwrap();
    }
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    let text = render_text(&nodes);
    assert_eq!(text.matches("C7").count(), 1, "{text}");
    assert_eq!(text.matches('L').count(), 1, "{text}");
    assert_eq!(text.matches('P').count(), 1, "{text}");
    assert_eq!(text.matches('+').count(), 2, "{text}");
    assert!(!text.contains("never"), "{text}");
}

#[test]
fn intl_formats_numbers_dates_and_plurals_in_portuguese_and_english() {
    let (nodes, session) = start(
        r#"
        <p id=result></p>
        <script>
            const date = new Date(Date.UTC(2026, 10, 27, 15, 5));
            const utc = { timeZone: "UTC" };
            document.getElementById("result").textContent = [
                new Intl.NumberFormat("pt-BR").format(1234567.891),
                new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" }).format(1234.5),
                new Intl.NumberFormat("pt-BR", { style: "currency", currency: "BRL" }).format(-9.9),
                new Intl.NumberFormat("en", { style: "percent" }).format(0.256),
                new Intl.NumberFormat("en", { notation: "compact" }).format(15300),
                new Intl.DateTimeFormat("pt-BR", { ...utc, dateStyle: "long" }).format(date),
                new Intl.DateTimeFormat("en-US", { ...utc, month: "short", day: "numeric", year: "numeric" }).format(date),
                date.toLocaleDateString("pt-BR", utc),
                new Intl.DateTimeFormat("en-US", { ...utc, hour: "numeric", minute: "2-digit" }).format(date),
                new Intl.PluralRules("en").select(1) + "/" + new Intl.PluralRules("en", { type: "ordinal" }).select(22),
                new Intl.RelativeTimeFormat("pt-BR").format(-3, "days"),
                new Intl.ListFormat("en").format(["a", "b", "c"]),
                ["é", "e", "f"].sort(new Intl.Collator("pt").compare).join(""),
                (1234.5).toLocaleString("en-US"),
                Intl.DateTimeFormat("en-US", utc) instanceof Intl.DateTimeFormat,
            ].join(" | ");
        </script>
    "#,
    );
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        render_text(&nodes),
        "1.234.567,891 | $1,234.50 | -R$\u{a0}9,90 | 26% | 15K | 27 de novembro de 2026 | Nov 27, 2026 | 27/11/2026 | 3:05 PM | one/two | há 3 dias | a, b, and c | eéf | 1,234.5 | true"
    );
}

#[test]
fn tree_walkers_follow_what_to_show_and_filters() {
    let (nodes, session) = start(
        r##"
        <div id=root><p>a<b>b</b></p><!-- c --><span class=skip>d<i>e</i></span><em>f</em></div>
        <span id=result></span>
        <script>
            const root = document.getElementById("root");
            const names = (walker) => { const out = []; let node; while ((node = walker.nextNode())) out.push(node.nodeName === "#text" ? node.data : node.nodeName); return out.join(","); };
            const all = names(document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT));
            const text = names(document.createTreeWalker(root, NodeFilter.SHOW_TEXT));
            const rejected = names(document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT, {
                acceptNode: (node) => node.className === "skip" ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT,
            }));
            const iterator = document.createNodeIterator(root, NodeFilter.SHOW_ELEMENT, (node) => node.nodeName === "I" ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP);
            document.getElementById("result").textContent = [all, text, rejected, iterator.nextNode()?.nodeName, iterator.nextNode()].join(" | ");
        </script>
    "##,
    );
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    assert!(
        render_text(&nodes).ends_with("P,B,SPAN,I,EM | a,b,d,e,f | P,B,EM | I |"),
        "{}",
        render_text(&nodes)
    );
}

#[test]
fn cssom_rules_reach_layout_without_changing_the_dom_text() {
    let (mut nodes, session) = start(
        r#"
        <style id=css>.a { color: red }</style>
        <p class=b>x</p>
        <script>
            const style = document.getElementById("css");
            style.sheet.insertRule(".b { display: none }", 1);
            const constructed = new CSSStyleSheet();
            constructed.replaceSync(".c { width: 10px }");
            document.adoptedStyleSheets = [constructed];
            document.body.setAttribute("data-rules", style.sheet.cssRules.length + ":" + style.textContent + ":" + document.styleSheets.length);
        </script>
    "#,
    );
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    let tree = format!("{nodes:?}");
    assert!(tree.contains("2:.a { color: red }:1"), "{tree}");
    assert!(
        tree.contains(".a { color: red }\\n.b { display: none }"),
        "{tree}"
    );
    assert!(tree.contains(".c { width: 10px }"), "{tree}");
    // Layout applies the inserted rule: the paragraph is hidden.
    let page =
        apollo_engine::layout::layout_with_assets(&nodes, Default::default(), 800, |word, _, _| {
            word.len() as i32 * 8
        });
    assert!(!format!("{:?}", page.commands).contains("\"x\""));
    let _ = session.observe(&mut nodes);
}

#[test]
fn input_updates_use_prototype_setter_and_fire_input_change_and_enter() {
    let (mut nodes, session) = start(
        r#"
        <form id=f method=post action="/login">
            <input type=hidden name=csrf value=tok123>
            <input id=email type=email name=login>
            <input id=pass type=password name=passwd>
            <button id=go type=submit name=step value=next>Next</button>
        </form>
        <p id=log></p>
        <script>
            const email = document.getElementById("email");
            const log = document.getElementById("log");
            // Simulate React's instance value tracker shadowing the prototype setter.
            const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
            let tracked = email.value;
            Object.defineProperty(email, "value", {
                configurable: true,
                get() { return desc.get.call(this); },
                set(v) { tracked = String(v); desc.set.call(this, v); },
            });
            email.addEventListener("input", (event) => {
                const changed = email.value !== tracked;
                tracked = email.value;
                log.textContent += `input:${email.value}:${changed}:${event.data}|`;
            });
            email.addEventListener("change", () => {
                log.textContent += `change:${email.value}|`;
            });
            email.addEventListener("keydown", (event) => {
                log.textContent += `key:${event.key}:${event.keyCode}|`;
            });
            document.getElementById("f").addEventListener("submit", (event) => {
                log.textContent += `submit:${event.submitter?.id ?? "none"}`;
            });
        </script>
    "#,
    );
    let email_handle = session.shared.document.borrow().by_id("email").unwrap();
    let pass_handle = session.shared.document.borrow().by_id("pass").unwrap();
    assert!(
        session
            .input(&mut nodes, email_handle, "a@b.c", false, false)
            .unwrap()
    );
    assert!(
        session
            .input(&mut nodes, pass_handle, "s3cr3t", true, false)
            .unwrap()
    );
    assert!(
        session
            .input(&mut nodes, email_handle, "a@b.c", true, true)
            .unwrap()
    );
    let effects = session.take_effects();
    assert!(effects.errors.is_empty(), "{:?}", effects.errors);
    assert_eq!(
        render_text(&nodes),
        "Next\ninput:a@b.c:true:a@b.c|change:a@b.c|key:Enter:13|submit:go"
    );
    let submit = effects.submit.expect("POST submission");
    assert_eq!(submit.url, "http://127.0.0.1/login");
    assert_eq!(submit.content_type, "application/x-www-form-urlencoded");
    assert_eq!(
        submit.body,
        "csrf=tok123&login=a%40b.c&passwd=s3cr3t&step=next"
    );
    // Exported nodes carry the live value without mutating getAttribute("value").
    assert!(format!("{nodes:?}").contains("\\u{1}value"));
}

#[test]
fn forms_support_request_submit_direct_submit_and_submit_buttons() {
    let (nodes, session) = start(
        r#"
        <form id=getform action="/search">
            <input id=q name=q value="rust">
            <button id=prevent type=submit>Go</button>
        </form>
        <form id=postform method=post action="/auth">
            <input name=user value="devis">
            <input type=checkbox name=remember value=yes checked>
            <input type=checkbox name=skip value=no>
        </form>
        <p id=state></p>
        <script>
            const state = document.getElementById("state");
            const getform = document.getElementById("getform");
            getform.addEventListener("submit", (event) => {
                state.textContent += "prevented:" + (event.submitter?.id ?? "none") + "|";
                event.preventDefault();
            });
            document.getElementById("prevent").click();
            const postform = document.getElementById("postform");
            postform.addEventListener("submit", () => { state.textContent += "should-not-run"; });
            // form.submit() submits directly without firing the submit event.
            postform.submit();
        </script>
    "#,
    );
    let effects = session.take_effects();
    assert!(effects.errors.is_empty(), "{:?}", effects.errors);
    assert_eq!(render_text(&nodes), "Go\nprevented:prevent|");
    let submit = effects.submit.expect("direct POST submit");
    assert_eq!(submit.url, "http://127.0.0.1/auth");
    assert_eq!(submit.body, "user=devis&remember=yes");

    // Now test GET form submission through requestSubmit without preventDefault.
    let (mut nodes, session) = start(
        r#"
        <form id=g action="/find">
            <input name=term value="apollo web">
            <input id=btn type=submit name=go value="1">
        </form>
        <script>
            document.getElementById("g").requestSubmit(document.getElementById("btn"));
        </script>
    "#,
    );
    let effects = session.take_effects();
    assert!(effects.errors.is_empty(), "{:?}", effects.errors);
    assert_eq!(
        effects.navigate.as_deref(),
        Some("http://127.0.0.1/find?term=apollo+web&go=1")
    );
    let _ = session.observe(&mut nodes);
}

#[test]
fn dom_parser_returns_real_documents_and_elements_expose_named_node_map() {
    let (nodes, session) = start(
        r#"
        <p id=out></p>
        <script>
            const parsed = new DOMParser().parseFromString('<b data-x="1">hi</b>', "text/html");
            const body = Document.prototype.getElementsByTagName.call(parsed, "body")[0];
            const bold = body.firstElementChild;
            const created = document.implementation.createHTMLDocument("t");
            document.getElementById("out").textContent = [
                parsed instanceof Document,
                body?.localName,
                bold?.textContent,
                bold?.attributes instanceof NamedNodeMap,
                bold?.attributes.getNamedItem("data-x")?.value,
                created instanceof Document,
                created.title,
            ].join("|");
        </script>
    "#,
    );
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(render_text(&nodes), "true|body|hi|true|1|true|t");
}

#[test]
fn clicks_on_field_decorations_focus_the_field_and_ask_the_browser_to_edit_it() {
    let (mut nodes, session) = start(
        r#"
        <div class=field><div class=outline id=outline>moldura</div><input id=email type=email></div>
        <div><a href=/x>link</a><span id=lonely>texto</span><input type=text></div>
    "#,
    );
    session.take_effects();
    let handle_of = |id: &str| session.shared.document.borrow().by_id(id).unwrap();
    let click = |nodes: &mut Vec<Node>, handle: u32| {
        session
            .task(nodes, |scripts| scripts.call("click", handle, 2, 2))
            .unwrap();
        let effects = session.take_effects();
        assert!(effects.errors.is_empty(), "{:?}", effects.errors);
        effects.focus
    };
    assert_eq!(
        click(&mut nodes, handle_of("outline")),
        Some(handle_of("email"))
    );
    // A group with a link keeps clicks to itself.
    assert_eq!(click(&mut nodes, handle_of("lonely")), None);
}

#[test]
fn modules_see_their_url_in_import_meta() {
    let mut nodes = parse(
        r#"<p id=out></p><script type=module>document.getElementById("out").textContent = new URL("../img/a.png", import.meta.url).href;</script>"#,
    )
    .unwrap();
    let session = DocumentScripts::start(
        &mut nodes,
        Some("https://example.com/app/page.html"),
        &[],
        &config(),
        None,
    )
    .unwrap();
    let errors = session.take_effects().errors;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(render_text(&nodes), "https://example.com/img/a.png");
}
