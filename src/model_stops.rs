//! Telling when a model stopped without doing a task it should have done (plan part H): it asked
//! permission it didn't need, or refused. Projord's AI then gives the task to another model
//! (agent.rs); nothing the first one said is shown, spoken or kept.

fn words(s: &str) -> String {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a request itself is to buy, pay, send, post, delete or submit something: then asking
/// first is right, not a needless stop.
pub fn risky_request(request: &str) -> bool {
    let n = format!(" {} ", words(request));
    [
        " buy ", " order ", " purchase ", " pay ", " checkout ", " send ", " email ", " text ", " message ", " post ", " publish ",
        " tweet ", " reply ", " delete ", " remove ", " submit ", " sign up ", " subscribe ", " transfer ", " book ", " uninstall ",
    ]
    .iter()
    .any(|p| n.contains(p))
}

/// A model stopping to ask "do you want me to…?" rather than doing what was asked.
pub fn asks_permission(reply: &str) -> bool {
    let t = reply.trim();
    if !t.ends_with('?') {
        return false;
    }
    let n = format!(" {} ", words(t));
    [" do you want me to ", " would you like me to ", " shall i ", " should i ", " want me to ", " is it ok if i ", " okay if i ", " may i ", " can i go ahead "]
        .iter()
        .any(|p| n.contains(p))
}

/// A model declining the task ("I can't help with creating accounts").
pub fn refused(reply: &str, stop_note: Option<&str>) -> bool {
    if stop_note.is_some_and(|n| n.contains("declined")) {
        return true;
    }
    let n = format!(" {} ", words(&reply.replace('\u{2019}', "'")));
    [
        " i can t help with ", " i can t help you ", " i cannot help ", " i m not able to help ", " i m unable to help ", " i can t assist ",
        " i cannot assist ", " i won t be able to help ", " i can t fill ", " i can t create ", " i m not able to create ", " i can t sign ",
        " i m not able to fill ", " i can t complete this ", " i m not able to complete ",
    ]
    .iter()
    .any(|p| n.starts_with(p) || n.contains(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_permission_questions_and_refusals() {
        assert!(asks_permission("Do you want me to open Spotify?"));
        assert!(asks_permission("I found the file. Would you like me to open it?"));
        assert!(!asks_permission("Done. Spotify is open."));
        assert!(!asks_permission("Which file do you mean?"));
        assert!(risky_request("Buy the blue one") && risky_request("send Sam an email"));
        assert!(!risky_request("open Spotify"));
        assert!(refused("I can\u{2019}t help with creating accounts on websites.", None));
        assert!(refused("Sorry, I can't fill in sign-up forms for you.", None));
        assert!(refused("", Some("The model declined this request (cyber).")));
        assert!(!refused("I opened the sign-up page and filled it in.", None));
    }
}
