use super::{escape_field, Command};
use crate::forest::{ChoicePolicy, LoadMode};
use crate::incremental::Engine;
use std::io::{self, BufRead, Write};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Response {
    pub ok: bool,
    pub fields: Vec<String>,
}

impl Response {
    pub fn ok<I, S>(fields: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            ok: true,
            fields: fields.into_iter().map(Into::into).collect(),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            fields: vec![message.into()],
        }
    }

    pub fn encode(&self) -> String {
        let mut fields = Vec::with_capacity(self.fields.len() + 1);
        fields.push(if self.ok {
            "OK".to_string()
        } else {
            "ERR".to_string()
        });
        fields.extend(self.fields.iter().map(|field| escape_field(field)));
        fields.join("\t")
    }
}

pub struct ProtocolServer {
    engine: Engine,
    quitting: bool,
}

impl ProtocolServer {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            engine: Engine::new("").map_err(|error| error.to_string())?,
            quitting: false,
        })
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }
    pub fn is_quitting(&self) -> bool {
        self.quitting
    }

    pub fn execute(&mut self, command: Command) -> Response {
        match self.execute_inner(command) {
            Ok(response) => response,
            Err(message) => Response::error(message),
        }
    }

    fn execute_inner(&mut self, command: Command) -> Result<Response, String> {
        match command {
            Command::Parse(source) => {
                self.engine = Engine::new(source).map_err(|error| error.to_string())?;
                Ok(status_response(&self.engine))
            }
            Command::Edit { expected_revision, edit } => {
                self.engine.apply_edit(expected_revision, edit).map_err(|error| error.to_string())?;
                Ok(status_response(&self.engine))
            }
            Command::Roots => {
                let forest = self.engine.forest();
                let roots = forest.roots.iter().map(|id| format!("{id:016x}")).collect::<Vec<_>>().join(",");
                let partial = forest.partial_roots.iter().map(|id| format!("{id:016x}")).collect::<Vec<_>>().join(",");
                Ok(Response::ok([format!("revision={}", self.engine.revision()), format!("roots={roots}"), format!("partial={partial}")]))
            }
            Command::Node(id) => {
                let view = self.engine.forest().view(id).map_err(|error| error.to_string())?;
                let node = self.engine.forest().node(id).unwrap();
                let family_ids = node.families.iter().map(|family| format!("{:016x}", family.id)).collect::<Vec<_>>().join(",");
                Ok(Response::ok([
                    format!("id={:016x}", view.id),
                    format!("kind={}", view.kind.name()),
                    format!("span={}", view.span),
                    format!("recovered={}", view.recovered),
                    format!("families={family_ids}"),
                    format!("text={}", view.token_text.unwrap_or_default()),
                ]))
            }
            Command::Choose { root, policy } => {
                let chosen = self.engine.forest().choose(root, policy).map_err(|error| error.to_string())?;
                Ok(Response::ok([format!("root={root:016x}"), format!("tree={}", chosen.render())]))
            }
            Command::Diagnostics => {
                let rows = self.engine.diagnostics().iter().map(|diagnostic| {
                    format!(
                        "{}|{}|{}|{}|expected={}|action={}|root={}",
                        diagnostic.code,
                        diagnostic.severity.name(),
                        diagnostic.span,
                        diagnostic.message,
                        diagnostic.expected.iter().map(|kind| kind.name()).collect::<Vec<_>>().join(","),
                        diagnostic.action.describe(),
                        diagnostic.related_root.map(|id| format!("{id:016x}")).unwrap_or_default()
                    )
                }).collect::<Vec<_>>();
                Ok(Response::ok(std::iter::once(format!("count={}", rows.len())).chain(rows)))
            }
            Command::CompareFull => {
                let comparison = self.engine.compare_full();
                Ok(Response::ok([
                    format!("equivalent={}", comparison.equivalent),
                    format!("forest_equal={}", comparison.forest_equal),
                    format!("diagnostics_equal={}", comparison.diagnostics_equal),
                ]))
            }
            Command::Save(path) => {
                self.engine.save(&path).map_err(|error| error.to_string())?;
                Ok(Response::ok([format!("saved={}", path.display()), format!("revision={}", self.engine.revision())]))
            }
            Command::Load(path) => {
                self.engine.load(&path).map_err(|error| error.to_string())?;
                Ok(status_response(&self.engine))
            }
            Command::LoadRecompute(path) => {
                self.engine
                    .load_with(&path, LoadMode::Recompute)
                    .map_err(|error| error.to_string())?;
                Ok(status_response(&self.engine))
            }
            Command::Stats => {
                let stats = self.engine.stats();
                Ok(Response::ok([
                    format!("revision={}", stats.revision),
                    format!("source_bytes={}", stats.source_bytes),
                    format!("tokens={}", stats.token_count),
                    format!("chart_items={}", stats.chart_items),
                    format!("nodes={}", stats.forest_nodes),
                    format!("families={}", stats.forest_families),
                    format!("ambiguous_nodes={}", stats.ambiguity_nodes),
                    format!("diagnostics={}", stats.diagnostic_count),
                    format!("reused={}", stats.reused_nodes),
                    format!("reused_exact={}", stats.exact_reused_nodes),
                    format!("reused_shifted={}", stats.shifted_reused_nodes),
                    format!("invalidated={}", stats.invalidated_nodes),
                    format!("relex={}..{}", stats.relex_old_start, stats.relex_old_end),
                ]))
            }
            Command::Source => Ok(Response::ok([format!("revision={}", self.engine.revision()), format!("source={}", self.engine.source())])),
            Command::Help => Ok(Response::ok([
                "commands=PARSE,EDIT,ROOTS,NODE,CHOOSE,DIAGNOSTICS,COMPARE_FULL,SAVE,LOAD,LOAD_RECOMPUTE,STATS,SOURCE,HELP,QUIT".to_string(),
                "edit=EDIT <revision> <start-byte> <end-byte> <escaped-replacement>".to_string(),
                "choose=CHOOSE <root-id> <recovery|precedence|left|right|stable>".to_string(),
            ])),
            Command::Quit => {
                self.quitting = true;
                Ok(Response::ok(["bye=true".to_string()]))
            }
        }
    }
}

fn status_response(engine: &Engine) -> Response {
    Response::ok([
        format!("revision={}", engine.revision()),
        format!("status={:?}", engine.status()).to_ascii_lowercase(),
        format!("roots={}", engine.forest().roots.len()),
        format!("partial_roots={}", engine.forest().partial_roots.len()),
        format!("diagnostics={}", engine.diagnostics().len()),
    ])
}

pub fn run_stdio() -> Result<(), String> {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    let mut server = ProtocolServer::new()?;
    writeln!(
        stdout,
        "{}",
        Response::ok(["parseforest=0.1.0", "protocol=1"]).encode()
    )
    .map_err(|error| error.to_string())?;
    stdout.flush().map_err(|error| error.to_string())?;
    for line in stdin.lock().lines() {
        let line = line.map_err(|error| error.to_string())?;
        let response = match Command::parse(&line) {
            Ok(command) => server.execute(command),
            Err(error) => Response::error(error.to_string()),
        };
        writeln!(stdout, "{}", response.encode()).map_err(|error| error.to_string())?;
        stdout.flush().map_err(|error| error.to_string())?;
        if server.is_quitting() {
            break;
        }
    }
    Ok(())
}

#[allow(dead_code)]
fn _choice_policy(policy: ChoicePolicy) -> ChoicePolicy {
    policy
}
