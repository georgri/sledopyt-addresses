use std::borrow::Cow;

pub fn canonical(raw: &str) -> Cow<'_, str> {
    let s = raw.trim().trim_end_matches('.');
    match s {
        "ул" | "улица" => "улица".into(),
        "пер" | "переулок" => "переулок".into(),
        "пр-д" | "прд" | "проезд" => "проезд".into(),
        "пркт" | "пр-кт" | "пр-т" | "просп" | "проспект" => {
            "проспект".into()
        }
        "наб" | "набережная" => "набережная".into(),
        "б-р" | "бул" | "бульвар" => "бульвар".into(),
        "пл" | "площадь" => "площадь".into(),
        "ш" | "шоссе" => "шоссе".into(),
        "лн" | "лин" | "линия" => "линия".into(),
        "ал" | "алл" | "аллея" => "аллея".into(),
        "туп" | "тупик" => "тупик".into(),
        "дор" | "дорога" => "дорога".into(),
        other => other.into(),
    }
}
pub fn parse(raw: &str) -> Vec<String> {
    let raw = raw.to_lowercase();
    let mut out = Vec::new();
    for token in raw
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|v| !v.is_empty())
    {
        if token.trim_end_matches('.') == "пр" {
            for k in ["проезд", "проспект"] {
                if !out.iter().any(|v| v == k) {
                    out.push(k.into());
                }
            }
        } else {
            let k = canonical(token).into_owned();
            if !out.contains(&k) {
                out.push(k)
            }
        }
    }
    out
}
