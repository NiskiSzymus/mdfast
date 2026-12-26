use super::*;
use similar::{DiffTag, TextDiff};

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Review {
    revision: u64,
    request: Option<String>,
    decision: Option<String>,
    comments: Vec<Comment>,
    proposed: Option<String>,
    history: Vec<String>,
    #[serde(skip)]
    shared: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Comment {
    comment_id: String,
    quote: String,
    comment: String,
    line: Option<usize>,
    revision: u64,
    resolved: bool,
    #[serde(skip)]
    submitted: bool,
}

fn diff<'a>(a: &'a str, b: &'a str) -> TextDiff<'a, 'a, 'a, str> {
    TextDiff::configure()
        .timeout(Duration::from_millis(250))
        .diff_lines(a, b)
}

const SIDE_BY_SIDE_COLUMN_WIDTH: usize = 49;

fn wrap_column(text: &str) -> Vec<String> {
    let mut remaining = text;
    let mut lines = Vec::new();
    loop {
        let Some((split, _)) = remaining.char_indices().nth(SIDE_BY_SIDE_COLUMN_WIDTH) else {
            lines.push(remaining.to_owned());
            break;
        };
        lines.push(remaining[..split].to_owned());
        remaining = &remaining[split..];
    }
    lines
}

fn without_line_ending(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

fn compare(a: &str, b: &str, columns: bool) -> String {
    let changes = diff(a, b);
    if !columns {
        return changes
            .unified_diff()
            .header("Current", "Proposed")
            .to_string();
    }
    let mut out = format!(
        "{:<width$} | Proposed\n",
        "Current",
        width = SIDE_BY_SIDE_COLUMN_WIDTH
    );
    let left: Vec<_> = a.split_inclusive('\n').collect();
    let right: Vec<_> = b.split_inclusive('\n').collect();
    for op in changes.ops() {
        let old = &left[op.old_range()];
        let new = &right[op.new_range()];
        for i in 0..old.len().max(new.len()) {
            let a = wrap_column(without_line_ending(old.get(i).copied().unwrap_or("")));
            let b = wrap_column(without_line_ending(new.get(i).copied().unwrap_or("")));
            for row in 0..a.len().max(b.len()) {
                out.push_str(&format!(
                    "{:<width$} | {}\n",
                    a.get(row).map(String::as_str).unwrap_or(""),
                    b.get(row).map(String::as_str).unwrap_or(""),
                    width = SIDE_BY_SIDE_COLUMN_WIDTH
                ));
                if out.len() > 3 * MAX_DOCUMENT {
                    out.push_str("… use unified diff for the remaining lines\n");
                    return out;
                }
            }
        }
    }
    out
}

fn take_change(current: &str, incoming: &str, index: usize) -> Option<String> {
    let changes = diff(current, incoming);
    let op = changes
        .ops()
        .iter()
        .filter(|o| o.tag() != DiffTag::Equal)
        .nth(index)?;
    let left: Vec<_> = current.split_inclusive('\n').collect();
    let right: Vec<_> = incoming.split_inclusive('\n').collect();
    Some(
        [
            left[..op.old_range().start].concat(),
            right[op.new_range()].concat(),
            left[op.old_range().end..].concat(),
        ]
        .concat(),
    )
}

impl Review {
    pub fn status(&self) -> Value {
        json!({"revision":self.revision,"review_id":self.request,
            "status":self.decision.as_deref().unwrap_or(if self.request.is_some(){"pending"}else{"open"}),
            "proposal_pending":self.proposed.is_some()})
    }
    pub fn changed(&mut self) {
        self.revision += 1;
        self.decision = None;
    }
    pub fn call(&mut self, tool: &str, args: &Value) -> Result<Value, String> {
        match tool {
            "mdfast_request_review" => {
                if self.request.is_none() || self.decision.is_some() {
                    self.request = Some(Uuid::new_v4().to_string());
                    self.decision = None;
                }
            }
            "mdfast_get_review_status" => {}
            "mdfast_get_document" => {
                return self
                    .shared
                    .last()
                    .map(|s| json!({"content":s}))
                    .ok_or_else(|| "No snapshot shared".into());
            }
            "mdfast_get_changes" => {
                if self.shared.len() != 2 {
                    return Err("Two shared snapshots required".into());
                }
                return Ok(json!({"diff":compare(&self.shared[0],&self.shared[1],false)}));
            }
            "mdfast_get_comments" => {
                return Ok(json!(
                    self.comments
                        .iter()
                        .filter(|c| c.submitted)
                        .collect::<Vec<_>>()
                ));
            }
            "mdfast_resolve_comment" => {
                let c = self
                    .comments
                    .iter_mut()
                    .find(|c| c.submitted && c.comment_id == args["comment_id"])
                    .ok_or("Unknown comment")?;
                c.resolved = true;
            }
            "mdfast_update_document" => {
                if args["revision"].as_u64() != Some(self.revision) || self.proposed.is_some() {
                    return Err("Stale revision or outstanding proposal".into());
                }
                let content = args["content"]
                    .as_str()
                    .filter(|s| s.len() <= MAX_DOCUMENT)
                    .ok_or("Invalid content")?;
                self.proposed = Some(content.into());
                self.request = Some(Uuid::new_v4().to_string());
                self.decision = None;
            }
            _ => return Err("Unsupported tool".into()),
        }
        Ok(self.status())
    }
    pub(super) fn latest(&self) -> Option<&str> {
        self.history.last().map(String::as_str)
    }
    pub(super) fn remember(&mut self, text: &str) {
        if self.history.last().is_none_or(|s| s != text) {
            self.history.push(text.into());
            if self.history.len() > 20 {
                self.history.remove(0);
            }
        }
    }
    fn replace(
        &mut self,
        id: &str,
        text: String,
        content: String,
    ) -> Result<Option<Effect>, String> {
        if content.len() > MAX_DOCUMENT {
            return Err("Merged document is too large".into());
        }
        self.remember(&text);
        self.decision = None;
        Ok(Some(Effect::Replace {
            id: id.into(),
            expected: text,
            content,
        }))
    }

    pub fn action(
        &mut self,
        id: &str,
        action: &str,
        text: String,
        selection: (usize, usize),
        comment: String,
    ) -> Result<Option<Effect>, String> {
        for c in self
            .comments
            .iter_mut()
            .filter(|c| !c.submitted && c.revision != self.revision)
        {
            if c.quote.is_empty() {
                c.line = None;
                continue;
            }
            let mut offsets = text.match_indices(&c.quote);
            c.line = offsets
                .next()
                .filter(|_| offsets.next().is_none())
                .map(|(i, _)| text[..i].matches('\n').count() + 1);
        }
        if !action.starts_with("restore-") {
            self.remember(&text);
        }
        match action {
            "approve" | "approve-share" | "reject" | "changes" => {
                if self.proposed.is_some() {
                    return Err("Apply or discard the proposal before deciding.".into());
                }
                if action == "approve-share" {
                    self.shared.push(text);
                    if self.shared.len() > 2 {
                        self.shared.remove(0);
                    }
                }
                if action == "changes" {
                    for c in &mut self.comments {
                        c.submitted = true;
                    }
                }
                self.decision = Some(
                    match action {
                        "reject" => "rejected",
                        "changes" => "changes_requested",
                        _ => "approved",
                    }
                    .into(),
                );
            }
            "revoke" => self.shared.clear(),
            "comment" => {
                let (start, end) = selection;
                let quote = text.get(start..end).ok_or("Select text again")?;
                if quote.len() > 4096
                    || comment.trim().is_empty()
                    || comment.len() > 2048
                    || self.comments.len() >= 100
                {
                    return Err(
                        "Use a shorter selection and enter a comment (100 comments max).".into(),
                    );
                }
                self.comments.push(Comment {
                    comment_id: Uuid::new_v4().to_string(),
                    quote: quote.into(),
                    comment,
                    line: Some(text[..start].matches('\n').count() + 1),
                    revision: self.revision,
                    resolved: false,
                    submitted: false,
                });
                self.decision = None;
            }
            "discard" => self.proposed = None,
            "compare" | "columns" => {
                let proposal = self
                    .proposed
                    .as_ref()
                    .or_else(|| self.history.iter().rev().find(|v| **v != text))
                    .ok_or("No previous snapshot")?;
                let content = compare(&text, proposal, action == "columns");
                return Ok(Some(Effect::Preview {
                    title: "Compare revisions".into(),
                    content,
                }));
            }
            "apply" => {
                let content = self.proposed.take().ok_or("No pending proposal")?;
                return self.replace(id, text, content);
            }
            "take" | "skip" => {
                let proposed = self.proposed.as_ref().ok_or("No pending proposal")?;
                if action == "skip" {
                    let rest = take_change(proposed, &text, 0).ok_or("No differences")?;
                    self.proposed = (rest != text).then_some(rest);
                } else {
                    let content = take_change(&text, proposed, 0).ok_or("No differences")?;
                    if &content == proposed {
                        self.proposed = None;
                    }
                    return self.replace(id, text, content);
                }
            }
            _ if action.starts_with("restore-") => {
                let index = action[8..]
                    .parse::<usize>()
                    .map_err(|_| "Invalid version")?;
                let content = self
                    .history
                    .get(index)
                    .ok_or("Version unavailable")?
                    .clone();
                return self.replace(id, text, content);
            }
            _ => return Err("Unknown review action".into()),
        }
        Ok(None)
    }

    pub fn render(&self, panel: &mut Panel) {
        let status = self.status();
        panel.lines.push(format!(
            "Revision {} · {}",
            self.revision,
            status["status"].as_str().unwrap_or("open")
        ));
        panel.lines.push(
            if self.shared.is_empty() {
                "No document text shared"
            } else {
                "Snapshot shared"
            }
            .into(),
        );
        for c in &self.comments {
            let state = if c.resolved {
                "Resolved"
            } else if c.submitted {
                "Sent"
            } else {
                "Draft"
            };
            panel.lines.push(format!(
                "{state} · {} · {}",
                c.line
                    .map(|n| format!("Line {n}"))
                    .unwrap_or("Unanchored".into()),
                c.comment
            ));
        }
        let mut button = |key: &str, label: &str| panel.buttons.push((key.into(), label.into()));
        if self.proposed.is_some() || self.history.len() > 1 {
            button("compare", "Compare revisions");
            button("columns", "Side by side");
        }
        if self.proposed.is_some() {
            button("take", "Apply first change");
            button("skip", "Skip first change");
            button("apply", "Apply full proposal");
            button("discard", "Discard proposal");
        } else if self.request.is_some() {
            button("comment", "Add comment · Ctrl+Shift+M");
            button("changes", "Send comments & request changes");
            button("approve", "Approve decision only");
            button("approve-share", "Approve & share full snapshot");
            button("reject", "Reject");
            button("hide", "Review later");
        }
        if !self.shared.is_empty() {
            button("revoke", "Stop sharing snapshot");
        }
        for index in (0..self.history.len()).rev() {
            button(
                &format!("restore-{index}"),
                &format!("Restore snapshot {}", index + 1),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_by_side_wraps_long_lines_without_losing_text() {
        let current = format!("# {}\n", "current-text-".repeat(12));
        let proposed = format!("# {}\n", "proposed-text-".repeat(12));
        let output = compare(&current, &proposed, true);
        let rows: Vec<_> = output.lines().skip(1).collect();
        let mut current_text = String::new();
        let mut proposed_text = String::new();

        assert!(rows.len() > 2);
        assert!(rows.iter().all(|row| {
            let Some((left, right)) = row.split_once(" | ") else {
                return false;
            };
            current_text.push_str(left.trim_end());
            proposed_text.push_str(right);
            left.chars().count() <= SIDE_BY_SIDE_COLUMN_WIDTH
                && right.chars().count() <= SIDE_BY_SIDE_COLUMN_WIDTH
        }));
        assert!(current_text.contains(&"current-text-".repeat(12)));
        assert!(proposed_text.contains(&"proposed-text-".repeat(12)));
    }

    #[test]
    fn decision_is_not_permission_to_read_and_expires_on_change() {
        let mut r = Review::default();
        r.call("mdfast_request_review", &json!({})).unwrap();
        r.action("id", "approve", "private".into(), (0, 0), String::new())
            .unwrap();
        assert_eq!(r.status()["status"], "approved");
        assert!(r.call("mdfast_get_document", &json!({})).is_err());
        r.changed();
        assert_eq!(r.status()["status"], "pending");
        assert!(
            r.call(
                "mdfast_update_document",
                &json!({"revision":0,"content":"bad"})
            )
            .is_err()
        );
    }
    #[test]
    fn drafts_stay_private_until_submission() {
        let mut r = Review::default();
        r.action("id", "comment", "a\nżółć".into(), (2, 4), "Explain".into())
            .unwrap();
        assert_eq!(
            r.call("mdfast_get_comments", &json!({})).unwrap(),
            json!([])
        );
        r.action("id", "changes", "a\nżółć".into(), (0, 0), String::new())
            .unwrap();
        let comments = r.call("mdfast_get_comments", &json!({})).unwrap();
        assert_eq!(comments[0]["quote"], "ż");
        assert_eq!(comments[0]["line"], 2);
    }
    #[test]
    fn apply_independent_hunks_without_dropping_eol() {
        assert_eq!(
            take_change("one\r\n2\r\n3", "x\r\n2\r\ny", 0).unwrap(),
            "x\r\n2\r\n3"
        );
        assert_eq!(take_change("one\n", "one\n2", 0).unwrap(), "one\n2");
    }
}
