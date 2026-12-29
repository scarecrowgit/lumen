//! Settings: the model, permissions, the sandbox, MCP servers, trusted folders.

use gpui::{AppContext, Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px};
use lumen_proto::*;
use lumen_ui::*;

use crate::shell::{Shell, cell, head, line, page};

/// Where `/style` leads.
pub const STYLE_TAB: usize = 5;

impl Shell {
    pub fn test_connection(&mut self, use_env: bool, cx: &mut Context<Self>) {
        let endpoint = self.endpoint.read(cx).text().trim().to_owned();
        if endpoint.is_empty() {
            self.error = "Enter the address of the endpoint.".into();
            return cx.notify();
        }
        let key = self.key.read(cx).text().trim().to_owned();
        self.send(Request::Connect { endpoint, key, use_env });
        cx.notify();
    }

    /// The rule rows are text fields, and every key in one is sent. What comes back is older than
    /// what is in the field by then, so only rules changed elsewhere make the rows anew.
    pub fn sync_rules(&mut self, cx: &mut Context<Self>) {
        let now = (self.s.project.clone(), self.s.rules.clone());
        if now == self.rules_seen {
            return;
        }
        let same_folder = now.0 == self.rules_seen.0;
        self.rules_seen = now;
        if same_folder && let Some(n) = self.rules_sent.iter().position(|r| *r == self.s.rules) {
            self.rules_sent.drain(..=n);
            return;
        }
        self.rules_sent.clear();
        self.rules = self.s.rules.clone();
        self.make_rule_fields(cx);
    }

    fn make_rule_fields(&mut self, cx: &mut Context<Self>) {
        self.rule_texts = self
            .rules
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let e = cx.new(|cx| {
                    let mut e = Editor::line("cargo test", cx);
                    e.set_text(r.matches.clone(), cx);
                    e
                });
                self.subs.push(cx.subscribe(&e, move |s: &mut Self, e, ev: &EditorEvent, cx| {
                    let t = e.read(cx).text().trim().to_owned();
                    if s.rule_texts.get(i).is_some_and(|x| *x == e) && matches!(ev, EditorEvent::Changed) {
                        s.rules[i].matches = t;
                        s.save_rules();
                    }
                    cx.notify();
                }));
                e
            })
            .collect();
    }

    fn save_rules(&mut self) {
        let rules: Vec<Rule> = self.rules.iter().filter(|r| !r.matches.is_empty()).cloned().collect();
        // No answer comes for what the daemon has already.
        if self.rules_sent.last().unwrap_or(&self.rules_seen.1) != &rules {
            self.rules_sent.push(rules.clone());
        }
        self.send(Request::SetRules { rules });
    }

    pub fn settings(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = row().gap(px(20.)).border_b_1().border_color(line_1()).children(["Models", "Permissions", "Sandbox", "MCP servers", "Folders", "Style"].iter().enumerate().map(|(i, t)| {
            let on = self.tab == i;
            div()
                .id(("tab", i))
                .tab_index(0)
                .pb(px(12.))
                .mb(px(-1.))
                .border_b_1()
                .border_color(if on { ink_strong() } else { gpui::transparent_black() })
                .text_color(if on { ink_strong() } else { ink_muted() })
                .cursor_pointer()
                .hover(|s| s.text_color(ink()))
                .focus_visible(|s| s.bg(surface_2()))
                .child(*t)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.tab = i;
                    cx.notify();
                }))
        }));
        let body = match self.tab {
            0 => self.models_tab(cx).into_any_element(),
            1 => self.permissions_tab(cx).into_any_element(),
            2 => self.sandbox_tab().into_any_element(),
            3 => self.servers_tab(cx).into_any_element(),
            4 => self.folders_tab(cx).into_any_element(),
            _ => self.style_tab(cx).into_any_element(),
        };
        page("settings")
            .child(row().items_end().gap(px(24.)).child(grow().display().child("Settings")).child(div().mono().subtle().child(select::text(self.s.settings_path.clone()))))
            .child(tabs)
            .child(motion::enter(("tab-in", self.tab), div().child(body), 0., 8.))
    }

    /// Endpoint, key, "Test connection" and what came of it. Also the first step of the first run.
    pub fn connect_form(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.s.connection.clone();
        let checking = c.state == ConnState::Checking;
        let hint = if c.has_key && self.key.read(cx).text().is_empty() { "The stored key is used unless you paste another" } else { "" };
        let state = match &c.state {
            ConnState::Checking => Some(motion::working("checking", div().small().child("Checking the endpoint…"))),
            ConnState::Connected { models } => Some(div().small().strong().child(if *models == 1 { "Connected. 1 model found.".to_owned() } else { format!("Connected. {models} models found.") }).into_any_element()),
            _ => None,
        };
        let trouble = match &c.state {
            ConnState::Rejected => Some(("The key was not accepted", "The endpoint answered, but refused this key. Check that it belongs to this provider, or paste a new one.".to_owned())),
            ConnState::Unreachable { detail } if detail.starts_with("it answered") => {
                Some(("This address does not work as a model endpoint", format!("Check its path: for most providers it ends with /v1. ({detail})")))
            }
            ConnState::Unreachable { detail } => {
                Some(("No answer from this address", format!("Check the endpoint and your network. A local server usually needs http:// and a port, for example http://localhost:11434/v1. ({detail})")))
            }
            ConnState::EngineFailed { detail } => Some(("The engine did not start", detail.clone())),
            _ => None,
        };
        col()
            .gap(px(18.))
            .child(col().gap(px(8.)).child(div().small().muted().child("Endpoint")).child(field(false).mono().child(self.endpoint.clone())))
            .child(col().gap(px(8.)).child(div().small().muted().child("Key")).child(field(false).mono().child(self.key.clone())).when(!hint.is_empty(), |d| d.child(div().small().subtle().child(hint))))
            .child(row().min_h(px(40.)).gap(px(14.)).child(button("test-connection", "Test connection", false).when(checking, |d| d.opacity(0.4)).when(!checking, |d| d.on_click(cx.listener(|s, _, _, cx| s.test_connection(false, cx))))).children(state))
            .children(trouble.map(|(a, b)| motion::enter("trouble", note().child(div().strong().child(select::text(a))).child(div().small().muted().child(select::text(b))), 0., 6.)))
    }

    fn models_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.s.connection.clone();
        let form = self.connect_form(cx).into_any_element();
        let title = |t: &'static str| div().pb(px(14.)).text_size(px(15.)).font_weight(MEDIUM).strong().child(t);
        col()
            .gap(px(36.))
            .when(c.scripted, |d| {
                d.child(note().max_w(px(560.)).child(div().strong().child("This is the demo")).child(div().small().muted().child(select::text("The model here is a script. Start lumen without --demo to connect a real one; the demo keeps its own settings and folder."))))
            })
            .child(col().max_w(px(560.)).child(title("Connection")).child(if c.scripted { div().muted().child(format!("Scripted model at {}", c.endpoint)).into_any_element() } else { form }))
            .child(
                col().max_w(px(760.)).child(title("Model for new chats")).child(self.model_settings(cx)),
            )
            .child(self.suggest_setting(cx))
    }

    fn suggest_setting(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.s.suggest;
        row()
            .max_w(px(560.))
            .gap(px(14.))
            .child(toggle("suggest", on).on_click(cx.listener(move |s, _, _, _| s.send(Request::SetSuggest { on: !on }))))
            .child(col().child(div().strong().child("Suggest the next message")).child(div().small().muted().child("Asks the model once more after each turn, which costs tokens. Tab takes the suggestion.")))
    }

    fn permissions_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.s.default_mode;
        let text = self.try_command.read(cx).text().to_owned();
        let (verdict, reason) = judge(&self.rules, mode, &text, self.s.sandbox.ok);
        let left = col()
            .w(px(320.))
            .flex_none()
            .child(div().pb(px(12.)).text_size(px(15.)).font_weight(MEDIUM).strong().child("Default mode"))
            .children(Mode::ALL.map(|m| {
                choice(m.key(), m == mode, col().gap(px(2.)).child(div().strong().child(m.name())).child(div().small().child(m.about())))
                    .on_click(cx.listener(move |s, _, _, _| s.send(Request::SetDefaultMode { mode: m })))
            }))
            .child(div().border_t_1().border_color(line_1()).pt(px(16.)).small().muted().child(select::text("Reading files with keys, changing Lumen's own files and leaving the sandbox always ask, whatever is set here.")));
        let rows = col().child(head(&[("Action", 26.), ("Matches", 44.), ("Decision", 30.)])).children(self.rules.iter().zip(&self.rule_texts).enumerate().map(|(i, (r, e))| {
            line()
                .items_center()
                .py(px(8.))
                .child(cell(26.).child(link(("rule-action", i), r.action.name()).text_decoration_0().body().text_color(ink()).on_click(cx.listener(move |s, _, _, cx| {
                    let a = &mut s.rules[i].action;
                    *a = match a {
                        RuleAction::Command => RuleAction::Network,
                        RuleAction::Network => RuleAction::Edit,
                        RuleAction::Edit => RuleAction::Tool,
                        RuleAction::Tool => RuleAction::Command,
                    };
                    s.save_rules();
                    cx.notify();
                }))))
                .child(cell(44.).mono().text_color(ink()).child(e.clone()))
                .child(
                    cell(30.)
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(small_button(("rule-decision", i), r.decision.name(), false).w(px(84.)).on_click(cx.listener(move |s, _, _, cx| {
                            s.rules[i].decision = s.rules[i].decision.next();
                            s.save_rules();
                            cx.notify();
                        })))
                        .child(link(("rule-remove", i), "Remove").on_click(cx.listener(move |s, _, _, cx| {
                            s.rules.remove(i);
                            s.make_rule_fields(cx);
                            s.save_rules();
                            cx.notify();
                        }))),
                )
        }));
        let project = self.s.project.clone();
        let right = grow()
            .child(
                row()
                    .pb(px(14.))
                    .gap(px(12.))
                    .child(grow().text_size(px(15.)).font_weight(MEDIUM).strong().child(format!("Rules for {}", self.project_name())))
                    .child(small_button("add-rule", "Add rule", true).on_click(cx.listener(move |s, _, _, cx| {
                        s.rules.push(Rule { folder: project.clone(), action: RuleAction::Command, matches: String::new(), decision: RuleDecision::Ask });
                        s.make_rule_fields(cx);
                        cx.notify();
                    }))),
            )
            .child(rows)
            .when(self.rules.is_empty(), |d| d.child(div().py(px(13.)).border_t_1().border_color(line_1()).muted().child(select::text("No rules yet. \"Always allow\" in a chat adds one here."))))
            .child(
                col()
                    .border_t_1()
                    .border_color(line_1())
                    .pt(px(24.))
                    .gap(px(12.))
                    .child(div().strong().child("Try a command"))
                    .child(field(false).mono().child(self.try_command.clone()))
                    .child(div().flex().items_baseline().gap(px(14.)).min_h(px(44.)).when(!verdict.is_empty(), |d| d.child(div().min_w(px(56.)).heading().child(verdict))).child(grow().muted().child(select::text(reason)))),
            );
        div().flex().flex_wrap().items_start().gap(px(48.)).child(left).child(right.min_w(px(420.)))
    }

    fn sandbox_tab(&self) -> impl IntoElement {
        let s = &self.s.sandbox;
        let facts = [
            ("This folder", "Read and write"),
            (".lumen, .claude, .mcp.json, .git/hooks, .git/config", "Read only"),
            (".env and files with keys", "Not readable"),
            ("Your home folder", "Not visible. Each project has a home of its own for caches"),
            ("Network", "Off. You allow it for one command or with a rule"),
            ("Other programs, D-Bus, the SSH agent", "Not visible"),
        ];
        col()
            .max_w(px(760.))
            .gap(px(24.))
            .child(if s.ok {
                div().child(select::text("Commands run in a sandbox (bubblewrap). This is what a command can reach:"))
            } else {
                note().child(div().strong().child("Sandbox isn't available")).child(div().small().muted().child(format!("Every command will ask first. Install bubblewrap (bwrap) and start Lumen again. {}", s.detail)))
            })
            .child(col().children(facts.map(|(a, b)| line().child(cell(45.).mono().text_color(ink()).child(select::text(a))).child(cell(55.).child(select::text(b))))))
            .child(div().small().subtle().child(select::text("The sandbox protects from mistakes of the agent and from harmful text in files. It is not a virtual machine. A command with network access can send the contents of this folder out.")))
    }

    fn servers_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.s.servers.clone();
        col()
            .child(row().pb(px(14.)).gap(px(5.)).muted().flex_wrap().child("Lumen reads servers from").child(div().mono().child(select::text(format!("{}/mcp.json", paths::tilde(paths::config()))))).child(select::text("and, in a trusted folder, from")).child(div().mono().child(select::text(".lumen/mcp.json"))).child("and").child(div().mono().child(select::text(".mcp.json"))))
            .when(list.is_empty(), |d| d.child(div().py(px(14.)).border_t_1().border_color(line_1()).child("No servers here.")))
            .children(list.into_iter().enumerate().map(|(i, s)| {
                let open = self.open_servers.contains(&s.name);
                let (n1, n2, key, on) = (s.name.clone(), s.name.clone(), format!("server:{}", s.name), s.on);
                let stopped = s.state == "Stopped";
                if s.state == "Unreadable" {
                    return col().border_t_1().border_color(line_1()).py(px(18.)).gap(px(12.)).child(div().mono().strong().child(select::text(s.from.clone()))).child(output(s.error.clone()));
                }
                col()
                    .border_t_1()
                    .border_color(line_1())
                    .child(
                        row()
                            .min_h(px(60.))
                            .gap(px(16.))
                            .child(
                                row()
                                    .id(("server", i))
                                    .tab_index(0)
                                    .w(px(200.))
                                    .flex_none()
                                    .gap(px(8.))
                                    .cursor_pointer()
                                    .focus_visible(|s| s.bg(surface_2()))
                                    .child(chevron(14., self.turn_of(format!("server-{}", s.name), open)))
                                    .child(div().strong().truncate().child(s.name.clone()))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        match s.open_servers.iter().position(|x| *x == n1) {
                                            Some(p) => drop(s.open_servers.remove(p)),
                                            None => s.open_servers.push(n1.clone()),
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(grow().mono().subtle().truncate().child(select::text(s.command.clone())))
                            .when(s.network, |d| d.child(div().small().strong().child("network")))
                            .child(div().w(px(100.)).flex_none().text_color(if stopped { ink_strong() } else { ink_muted() }).child(s.state.clone()))
                            .child(div().w(px(80.)).flex_none().muted().child(match s.tools.len() { 0 => "No tools".to_owned(), 1 => "1 tool".into(), n => format!("{n} tools") }))
                            .child(toggle(("server-on", i), on).on_click(cx.listener(move |s, _, _, _| s.send(Request::Toggle { key: key.clone(), on: !on })))),
                    )
                    .when(!s.error.is_empty(), |d| {
                        d.child(col().pl(px(22.)).pb(px(18.)).gap(px(12.)).items_start().child(output(s.error.clone()).w_full()).child(small_button(("restart", i), "Restart", false).on_click(cx.listener(move |s, _, _, _| s.send(Request::RestartServer { name: n2.clone() })))))
                    })
                    .when(open, |d| {
                        d.child(motion::enter(
                            ("tools-in", i),
                            col()
                                .pl(px(22.))
                                .pb(px(14.))
                                .when(s.tools.is_empty(), |d| d.child(div().small().muted().child(select::text("Tools appear once the server has started, with the first message of a chat."))))
                                .children(s.tools.iter().map(|(n, t)| div().flex().gap(px(16.)).py(px(7.)).child(div().w(px(220.)).flex_none().mono().child(select::text(n.clone()))).child(grow().small().muted().child(select::text(t.clone()))))),
                            0.,
                            -6.,
                        ))
                    })
            }))
    }

    fn style_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.s.style.clone();
        let mut list = vec![(String::new(), "Nothing is added to what the model is told.".to_owned(), String::new())];
        list.extend(self.s.styles.iter().map(|s| (s.name.clone(), s.about.clone(), paths::tilde(&s.path))));
        col()
            .max_w(px(760.))
            .child(div().pb(px(20.)).max_w(px(600.)).muted().child(select::text("How the agent writes to you, in every chat. A change reaches a running chat with your next message. Styles are Markdown files in output-styles/, in .claude or ~/.claude.")))
            .children(list.into_iter().enumerate().map(|(i, (name, about, path))| {
                let on = name == chosen;
                let title = if name.is_empty() { "None".to_owned() } else { name.clone() };
                line()
                    .id(("style", i))
                    .tab_index(0)
                    .items_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(surface_1()))
                    .focus_visible(|s| s.bg(surface_2()))
                    .child(cell(40.).child(div().strong().truncate().child(title)).child(div().small().subtle().truncate().child(about)))
                    .child(cell(48.).mono().subtle().child(div().truncate().child(path)))
                    .child(cell(12.).small().strong().child(if on { "Chosen" } else { "" }))
                    .on_click(cx.listener(move |s, _, _, _| s.send(Request::SetStyle { name: name.clone() })))
            }))
    }

    fn folders_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let list: Vec<Project> = self.s.projects.iter().filter(|p| matches!(p.trust, Trust::Trusted | Trust::Changed)).cloned().collect();
        let off: Vec<Project> = self.s.projects.iter().filter(|p| p.trust == Trust::Declined).cloned().collect();
        col()
            .child(div().pb(px(20.)).max_w(px(600.)).muted().child(select::text("Automations, extensions and MCP servers from these folders can run. If their files change outside Lumen, it asks you again.")))
            .when(list.is_empty(), |d| d.child(div().py(px(14.)).child(select::text("No trusted folders. Lumen asks when you open one that has something to run."))))
            .when(!list.is_empty(), |d| d.child(head(&[("Folder", 40.), ("What can run", 38.), ("", 22.)])))
            .children(list.into_iter().enumerate().map(|(i, p)| {
                let path = p.path.clone();
                line()
                    .items_center()
                    .child(cell(40.).child(div().mono().strong().child(select::text(paths::tilde(&p.path)))).when(p.trust == Trust::Changed, |d| d.child(div().small().text_color(ink()).child(select::text("Files changed. Waiting for your review.")))))
                    .child(cell(38.).child(what_runs(&p)))
                    .child(cell(22.).flex().justify_end().child(small_button(("stop-trust", i), "Stop trusting", false).on_click(cx.listener(move |s, _, _, _| s.send(Request::StopTrusting { path: path.clone() })))))
            }))
            .children(off.into_iter().enumerate().map(|(i, p)| {
                let path = p.path.clone();
                line()
                    .items_center()
                    .child(cell(40.).child(div().mono().child(select::text(paths::tilde(&p.path)))).child(div().small().subtle().child("Opened without them")))
                    .child(cell(38.).child(what_runs(&p)))
                    .child(cell(22.).flex().justify_end().child(small_button(("review", i), "Review", false).on_click(cx.listener(move |s, _, _, cx| s.review(&path, cx)))))
            }))
    }
}

fn what_runs(p: &Project) -> String {
    let n = |g: &str, one: &str, many: &str| match p.runs.iter().filter(|r| r.group == g).count() {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    };
    [n("Automations", "automation", "automations"), n("Extensions", "extension", "extensions"), n("MCP servers", "MCP server", "MCP servers"), n("Skill commands", "skill command", "skill commands")].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// What would happen to a command: the same code the daemon decides with.
fn judge(rules: &[Rule], mode: Mode, text: &str, sandbox: bool) -> (&'static str, String) {
    use lumend::policy::{Action, Verdict, decide};
    if text.trim().is_empty() {
        return ("", "Type a command to see which rule decides.".into());
    }
    match decide(mode, rules, sandbox, &Action::Command { command: text.into(), network: false, outside: false }) {
        Verdict::Allow => ("Allow", format!("A rule or {} allows it. Automations that check commands still look first.", mode.name())),
        Verdict::Ask { why, .. } => ("Ask", why),
        Verdict::Block { reason } => ("Block", reason),
    }
}
