use super::{escape_field, Command};
use crate::diagnostics::render_row_wire;
use crate::forest::ChoicePolicy;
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
            Command::DiagLedger { page_size, cursor } => {
                let cursor = cursor.unwrap_or_else(|| {
                    crate::diagnostics::DiagnosticLedgerCursor::first(
                        self.engine.diagnostic_ledger().to_revision,
                    )
                });
                let page = self
                    .engine
                    .diagnostic_ledger_page(cursor, page_size)
                    .map_err(|error| error.to_string())?;
                Ok(render_ledger_page(&page))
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
                "commands=PARSE,EDIT,ROOTS,NODE,CHOOSE,DIAGNOSTICS,DIAG_LEDGER,COMPARE_FULL,SAVE,LOAD,STATS,SOURCE,HELP,QUIT".to_string(),
                "edit=EDIT <revision> <start-byte> <end-byte> <escaped-replacement>".to_string(),
                "choose=CHOOSE <root-id> <recovery|precedence|left|right|stable>".to_string(),
                "ledger=DIAG_LEDGER [page-size] [cursor] (aliases DIAGNOSTIC_LEDGER|LEDGER|DIAG_LIFECYCLE)".to_string(),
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

fn render_ledger_page(page: &crate::diagnostics::DiagnosticLedgerPage) -> Response {
    let counts = page.rows.iter().fold((0usize, 0, 0, 0, 0, 0), |acc, row| {
        let (preserved, shifted, invalidated, fixed, reidentified, born) = acc;
        match row.kind {
            crate::diagnostics::LifecycleKind::Preserved => (
                preserved + 1,
                shifted,
                invalidated,
                fixed,
                reidentified,
                born,
            ),
            crate::diagnostics::LifecycleKind::Shifted => (
                preserved,
                shifted + 1,
                invalidated,
                fixed,
                reidentified,
                born,
            ),
            crate::diagnostics::LifecycleKind::Invalidated => (
                preserved,
                shifted,
                invalidated + 1,
                fixed,
                reidentified,
                born,
            ),
            crate::diagnostics::LifecycleKind::Fixed => (
                preserved,
                shifted,
                invalidated,
                fixed + 1,
                reidentified,
                born,
            ),
            crate::diagnostics::LifecycleKind::Reidentified => (
                preserved,
                shifted,
                invalidated,
                fixed,
                reidentified + 1,
                born,
            ),
            crate::diagnostics::LifecycleKind::Born => (
                preserved,
                shifted,
                invalidated,
                fixed,
                reidentified,
                born + 1,
            ),
        }
    });
    let (preserved, shifted, invalidated, fixed, reidentified, born) = counts;
    let mut fields = vec![
        format!("ledger_id={:016x}", page.ledger_id),
        format!("revision={}", page.revision),
        format!("from_revision={}", page.from_revision),
        format!("page_size={}", page.page_size),
        format!("returned={}", page.rows.len()),
        format!("total={}", page.total),
        format!(
            "counts=preserved={preserved},shifted={shifted},invalidated={invalidated},fixed={fixed},reidentified={reidentified},born={born}"
        ),
        format!(
            "next={}",
            page.next
                .as_ref()
                .map(|cursor| cursor.encode())
                .unwrap_or_else(|| "-".to_string())
        ),
    ];
    fields.extend(page.rows.iter().map(render_row_wire));
    Response::ok(fields)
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
