//! Projord's plans and credit packs, as Pano says them. Part of Projord's AI (mod.rs re-exports it).

#[allow(unused_imports)]
use super::*;

// --- Plans ---------------------------------------------------------------------------------------

/// One plan, from Projord's plan list.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub id: String,
    pub name: String,
    /// Prices in cents; None for a plan priced by contract (Enterprise).
    pub month: Option<u64>,
    pub year: Option<u64>,
    /// Usage as a multiple of Free's.
    pub multiple: Option<f64>,
    /// Enterprise: its smallest plan, once Projord's list gives it (`from`): the credits a month
    /// everyone in the organization shares, and its price in cents a month and a year.
    pub from: Option<(u64, u64, Option<u64>)>,
    /// Enterprise: Projord's page that works out the price for a team and sells it (`url`, on
    /// accounts.projord.com), once Projord's list gives it.
    pub page: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pack {
    /// Projord's id for it, to buy it (empty when the list didn't give one).
    pub id: String,
    pub cents: u64,
    /// Credits it adds.
    pub credits: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plans {
    pub plans: Vec<Plan>,
    pub packs: Vec<Pack>,
    /// False while plans can't be bought yet ("Coming soon" on the plans page).
    pub on_sale: Option<bool>,
}

/// Projord's public plan list, `GET /api/plans`: the same list the plans page shows.
pub fn parse_plans(v: &Value) -> Option<Plans> {
    let plans: Vec<Plan> = v["plans"]
        .as_array()?
        .iter()
        .filter_map(|p| {
            let name = p["name"].as_str()?.to_string();
            Some(Plan {
                id: p["id"].as_str().unwrap_or(&name).to_lowercase(),
                month: p["price_cents"]["month"].as_u64(),
                year: p["price_cents"]["year"].as_u64(),
                multiple: p["free_multiple"].as_f64(),
                from: p["from"]["credits_per_month"].as_u64().filter(|&c| c > 0).and_then(|c| {
                    p["from"]["price_cents"]["month"].as_u64().map(|m| (c, m, p["from"]["price_cents"]["year"].as_u64()))
                }),
                page: p["url"].as_str().filter(|u| u.starts_with(ACCOUNTS_PAGES)).map(str::to_string), // gate: compares an address
                name,
            })
        })
        .collect();
    if plans.is_empty() {
        return None;
    }
    let packs = v["packs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some(Pack { id: p["id"].as_str().unwrap_or("").to_string(), cents: p["price_cents"].as_u64()?, credits: p["credits"].as_u64() }))
        .collect();
    Some(Plans { plans, packs, on_sale: v["sales_open"].as_bool() })
}

pub fn fetch_plans() -> Result<Plans> {
    let v = get("/api/plans", false)?;
    parse_plans(&v).ok_or_else(|| anyhow!("Projord sent a plan list Panoram doesn't understand"))
}

/// "$10", "$9.50", or "$1,250".
pub fn dollars(cents: u64) -> String {
    if cents % 100 == 0 {
        format!("${}", grouped(cents / 100))
    } else {
        format!("${}.{:02}", grouped(cents / 100), cents % 100)
    }
}

/// "1,750,000": a whole number with its thousands marked.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "5,000 credits", or "1 credit".
pub fn credits(n: u64) -> String {
    format!("{} credit{}", grouped(n), if n == 1 { "" } else { "s" })
}

/// "4", or "2.5".
pub fn number(x: f64) -> String {
    if (x - x.round()).abs() < 0.01 {
        format!("{}", x.round() as i64)
    } else {
        format!("{x:.1}")
    }
}

use crate::connectors::and_list;

const SHOW: &str = "I can open the plans page if you'd like to see them.";
const CANT_CHECK: &str = "I can't check the plans right now, but I can open the plans page for you.";

/// The answer to "what plans are there?": each paid plan with its price a month and a year, so
/// neither is forgotten when choosing.
pub fn plans_line(p: &Plans) -> String {
    let free = p.plans.iter().find(|x| x.month == Some(0));
    let paid: Vec<&Plan> = p.plans.iter().filter(|x| x.month.is_some_and(|m| m > 0)).collect();
    let teams: Vec<&Plan> = p.plans.iter().filter(|x| x.month.is_none()).collect();
    let mut s = free.map(|f| format!("There's {}. ", f.name)).unwrap_or_default();
    for (i, x) in paid.iter().enumerate() {
        let usage = match x.multiple {
            Some(m) if i == 0 => format!(", with {} times Free's usage", number(m)),
            Some(m) => format!(", with {} times", number(m)),
            None => String::new(),
        };
        s.push_str(&format!("{} is {}{usage}. ", x.name, price(x.month.unwrap_or(0), x.year)));
    }
    for x in teams {
        s.push_str(&team_line(x));
        s.push(' ');
    }
    if p.on_sale == Some(false) {
        s.push_str("They go on sale soon. ");
    }
    s.push_str(SHOW);
    s
}

/// "$20 a month, or $200 a year", or "$20 a month" without a yearly price.
pub fn price(month: u64, year: Option<u64>) -> String {
    match year {
        Some(y) if y > 0 => format!("{} a month, or {} a year", dollars(month), dollars(y)),
        _ => format!("{} a month", dollars(month)),
    }
}

/// Enterprise's price, said: from its smallest plan once Projord's list has one.
fn team_line(x: &Plan) -> String {
    match x.from {
        Some((c, m, y)) => format!("{} starts at {} a month, shared by everyone in the organization, for {}.", x.name, credits(c), price(m, y)),
        None => format!("{} is priced for your team.", x.name),
    }
}

/// The answer to "how much is Pro?". `name` as said.
pub fn plan_price_line(p: &Plans, name: &str) -> String {
    let Some(x) = p.plans.iter().find(|x| x.name.eq_ignore_ascii_case(name) || x.id.eq_ignore_ascii_case(name)) else {
        let names: Vec<String> = p.plans.iter().map(|x| x.name.clone()).collect();
        return format!("There's no plan called {name}. The plans are {}. {SHOW}", and_list(&names).replace(", and", " and"));
    };
    let usage = x.multiple.filter(|_| x.month != Some(0)).map(|m| format!(", with {} times Free's usage", number(m))).unwrap_or_default();
    let mut s = match (x.month, x.year) {
        (Some(0), _) => format!("{} costs nothing.", x.name),
        (Some(m), Some(y)) if y > 0 => format!("{} is {} a month, or {} a year{usage}.", x.name, dollars(m), dollars(y)),
        (Some(m), _) => format!("{} is {} a month{usage}.", x.name, dollars(m)),
        (None, _) => team_line(x),
    };
    if p.on_sale == Some(false) && x.month.is_some_and(|m| m > 0) {
        s.push_str(" It goes on sale soon.");
    }
    s.push(' ');
    s.push_str(SHOW);
    s
}

/// The answer to "how much are credit packs?".
pub fn packs_line(p: &Plans) -> String {
    if p.packs.is_empty() {
        return format!("There are no credit packs right now. {SHOW}");
    }
    let mut s = if p.packs.iter().all(|k| k.credits.is_some()) {
        let each: Vec<String> = p
            .packs
            .iter()
            .enumerate()
            .map(|(i, k)| {
                let c = credits(k.credits.unwrap_or(0));
                if i == 0 { format!("The {} pack gives {c}", dollars(k.cents)) } else { format!("the {} pack {c}", dollars(k.cents)) }
            })
            .collect();
        format!("{}. ", and_list(&each).replace(", and", " and"))
    } else {
        let prices: Vec<String> = p.packs.iter().map(|k| dollars(k.cents)).collect();
        format!("Credit packs are {}. ", and_list(&prices).replace(", and", " and"))
    };
    s.push_str("Credits are used once the day's usage runs out. ");
    s.push_str(SHOW);
    s
}

/// The answer to a plans question, fetched live.
pub fn answer(asked: &Ask) -> String {
    match asked {
        Ask::UsageLeft => usage_answer(),
        Ask::ShowPlans => {
            crate::connect::open_page(&crate::account::web_page(PLANS_PAGE)); // gate: a page opened in the browser
            "I've opened the plans page.".to_string()
        }
        Ask::Plans | Ask::Price(_) | Ask::Packs => match fetch_plans() {
            Ok(p) => match asked {
                Ask::Price(name) => plan_price_line(&p, name),
                Ask::Packs => packs_line(&p),
                _ => plans_line(&p),
            },
            Err(e) => {
                crate::logs::append("projord", &format!("plans: {e:#}"));
                CANT_CHECK.to_string()
            }
        },
    }
}
