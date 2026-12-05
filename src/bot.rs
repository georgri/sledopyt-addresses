use crate::{
    formula::Formula,
    geo::{self, Geocoder},
    index::{Address, Index, searchable},
    storage::{self, Choices},
};
use anyhow::{Result, ensure};
use reqwest::blocking::Client;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
    path::PathBuf,
    time::Duration,
};

#[derive(Deserialize)]
struct Update {
    update_id: i64,
    message: Option<Message>,
}
#[derive(Deserialize)]
struct Message {
    chat: Peer,
    from: Option<Peer>,
    #[serde(default)]
    text: String,
    location: Option<Location>,
}
#[derive(Deserialize)]
struct Peer {
    id: i64,
}
#[derive(Deserialize)]
struct Location {
    latitude: f64,
    longitude: f64,
}
#[derive(Default)]
struct Session {
    results: Vec<Address>,
    offset: usize,
    location: Option<(f64, f64)>,
}

struct Telegram {
    http: Client,
    base: String,
}
impl Telegram {
    fn request<T: serde::de::DeserializeOwned>(&self, method: &str, body: Value) -> Result<T> {
        #[derive(Deserialize)]
        struct Reply<T> {
            ok: bool,
            result: Option<T>,
            error_code: Option<i64>,
        }
        let resp = self
            .http
            .post(format!("{}/{method}", self.base))
            .json(&body)
            .send()
            .map_err(|e| e.without_url())?;
        let status = resp.status();
        let reply: Reply<T> = resp.json().map_err(|e| e.without_url())?;
        ensure!(
            status.is_success() && reply.ok,
            "Telegram {method} returned {}",
            reply.error_code.unwrap_or(i64::from(status.as_u16()))
        );
        reply
            .result
            .ok_or_else(|| anyhow::anyhow!("missing Telegram {method} result"))
    }
    fn text(&self, chat: i64, text: &str) -> Result<()> {
        for part in split_message(text, 3800) {
            self.request::<Value>("sendMessage", json!({"chat_id":chat,"text":part}))?;
        }
        Ok(())
    }
    fn keyboard(&self, chat: i64, text: &str, rows: Vec<Vec<Value>>) -> Result<()> {
        self.request::<Value>("sendMessage",json!({"chat_id":chat,"text":text,"reply_markup":{"keyboard":rows,"resize_keyboard":true,"one_time_keyboard":true}}))?;
        Ok(())
    }
    fn location_prompt(&self, chat: i64, count: usize) -> Result<()> {
        self.keyboard(chat,&format!("Хочешь отсортировать найденные адреса по расстоянию от текущего местоположения?\nОценка времени: около {} сек. (геокодирование через OpenStreetMap)\nНажми кнопку ниже, чтобы отправить геопозицию. После получения геопозиции сортировка начнётся автоматически.",count.max(1)),
            vec![vec![json!({"text":"📍 Отправить текущую геопозицию","request_location":true})]])
    }
}

fn split_message(mut s: &str, limit: usize) -> Vec<&str> {
    let mut parts = Vec::new();
    while s.len() > limit {
        let mut end = limit;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        if let Some(i) = s[..end].rfind('\n').filter(|i| *i > 0) {
            parts.push(&s[..i]);
            s = &s[i + 1..];
        } else {
            parts.push(&s[..end]);
            s = &s[end..];
        }
    }
    if !s.is_empty() {
        parts.push(s);
    }
    parts
}

pub struct Bot {
    index: Index,
    geo: Geocoder,
    tg: Telegram,
    path: PathBuf,
    choices: Choices,
    filters: Choices,
    filter_path: PathBuf,
    sessions: HashMap<i64, Session>,
}
impl Bot {
    pub fn new(token: &str, index: Index, geo: Geocoder, path: PathBuf) -> Result<Self> {
        let choices = storage::choices(&path)?;
        let filter_path = path.with_extension("street-types.json");
        let filters = storage::read(&filter_path)?;
        let tg = Telegram {
            base: format!("https://api.telegram.org/bot{token}"),
            http: Client::builder().timeout(Duration::from_secs(70)).build()?,
        };
        Ok(Self {
            index,
            geo,
            tg,
            path,
            choices,
            filters,
            filter_path,
            sessions: HashMap::new(),
        })
    }
    pub fn run(&mut self) {
        let mut offset = 0;
        let mut ready = false;
        loop {
            let updates: Vec<Update> = match self
                .tg
                .request("getUpdates", json!({"timeout":60,"offset":offset}))
            {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("getUpdates: {e}");
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            };
            if !ready {
                eprintln!("Telegram long polling ready");
                ready = true;
            }
            for u in updates {
                offset = u.update_id + 1;
                if let Some(m) = u.message {
                    if let Err(e) = self.handle(m) {
                        eprintln!("handle message: {e}");
                    }
                }
            }
        }
    }
    fn handle(&mut self, m: Message) -> Result<()> {
        let chat = m.chat.id;
        let user = m.from.map_or(0, |p| p.id);
        let text = m.text.trim();
        if let Some(l) = m.location {
            self.sessions.entry(user).or_default().location = Some((l.latitude, l.longitude));
            return self.sort(chat, user, true);
        }
        if chat == 0 || text.is_empty() {
            return Ok(());
        }
        let (command, arg) = text
            .split_once(char::is_whitespace)
            .map_or((text, ""), |(c, a)| (c, a.trim()));
        match command.to_ascii_lowercase().as_str() {
            "/start" => self.tg.text(chat, START),
            "/help" => self.tg.text(chat, HELP),
            "/cities" => self.tg.text(chat, CITIES),
            "/cityname" if arg.is_empty() => self
                .tg
                .text(chat, "Формат: /cityname <подстрока названия города>"),
            "/cityname" => self.suggest(chat, arg),
            "/city" => self.add(chat, user, arg),
            "/street" => self.street_filter(chat, user, arg),
            "/citylist" => {
                let Some(codes) = self.choices.get(&user) else {
                    return self.tg.text(
                        chat,
                        "Список выбранных городов пуст. Используй /cityname и /city <код>.",
                    );
                };
                let mut s = String::from("Выбранные города:\n");
                for code in codes {
                    if let Some(c) = self.index.cities.get(code) {
                        writeln!(s, "- {code} — {}", c.name)?;
                    }
                }
                self.tg.text(chat, &s)
            }
            "/cityclear" => {
                let mut next = self.choices.clone();
                next.remove(&user);
                if storage::save(&self.path, &next).is_err() {
                    return self.tg.text(chat, "Не удалось очистить список городов.");
                }
                self.choices = next;
                self.sessions.remove(&user);
                self.tg.text(chat, "Список выбранных городов очищен.")
            }
            "/more" => self.page(chat, user, ""),
            "/loc" => self.tg.location_prompt(chat, 1),
            "/sortdistance" => self.sort(chat, user, false),
            _ if !self.choices.contains_key(&user) => self.suggest(chat, text),
            _ => self.formula(chat, user, text),
        }
    }
    fn suggest(&self, chat: i64, query: &str) -> Result<()> {
        let list = self.index.city_search(query, 50);
        if list.is_empty() {
            return self.tg.text(
                chat,
                "Ничего не найдено. Попробуй другой фрагмент названия.",
            );
        }
        let mut text = format!(
            "Найдено городов: {0} (показаны первые {0})\nОтсортировано от более крупных к меньшим.\nВыбери код командой /city <код> или нажми кнопку ниже.\n\n",
            list.len()
        );
        let mut keys = Vec::new();
        for (code, c) in list {
            writeln!(
                text,
                "{code} — {}\n  путь: {}",
                c.name,
                self.index.city_path(code)
            )?;
            keys.push(json!({"text":format!("/city {code}")}));
        }
        if text.len() > 3800 {
            self.tg.text(chat, &text)?;
            text = "Кнопки выбора города:".into();
        }
        self.tg
            .keyboard(chat, &text, keys.chunks(2).map(|p| p.to_vec()).collect())
    }
    fn add(&mut self, chat: i64, user: i64, arg: &str) -> Result<()> {
        let codes: Vec<_> = arg
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .collect();
        if codes.is_empty() {
            return self.tg.text(chat, "Формат: /city <код> [код2 ...]");
        }
        let mut next = self.choices.clone();
        let merged = next.entry(user).or_default();
        let before = merged.len();
        for code in codes {
            let Some(city) = self.index.cities.get(code) else {
                return self.tg.text(
                    chat,
                    &format!("Город с кодом {code} не найден. Используй /cityname <название>"),
                );
            };
            if !city.kind.is_empty() && !searchable(&city.kind) {
                return self.tg.text(
                    chat,
                    &format!(
                        "Код {code} относится не к городу/подрегиону. Выбери город через /cityname."
                    ),
                );
            }
            if !merged.iter().any(|c| c == code) {
                merged.push(code.to_owned());
            }
        }
        let total = merged.len();
        if before == total {
            return self.tg.text(
                chat,
                "Эти города уже выбраны. /citylist покажет текущий список.",
            );
        }
        if storage::save(&self.path, &next).is_err() {
            return self.tg.text(chat, "Не удалось сохранить выбор города");
        }
        self.choices = next;
        self.sessions.remove(&user);
        self.tg.text(chat,&format!("Добавлено городов: {}.\nТеперь выбрано: {total}.\nПоиск будет идти по выбранным городам и их дочерним кодам.\nИспользуй /citylist для просмотра.",total-before))
    }
    fn street_filter(&mut self, chat: i64, user: i64, raw: &str) -> Result<()> {
        let current = self
            .filters
            .get(&user)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if raw.trim().is_empty() {
            let status = if current.is_empty() {
                "все".into()
            } else {
                current.join(", ")
            };
            return self.tg.text(chat,&format!("Типы улиц: {status}.\n/street ул пер — улицы и переулки\n/street пр — проезды и проспекты\n/street все — снять фильтр"));
        }
        let reset = matches!(
            raw.trim().to_lowercase().as_str(),
            "все" | "всё" | "all" | "*"
        );
        let kinds = if reset {
            Vec::new()
        } else {
            sledopyt_addresses::street::parse(raw)
        };
        if kinds.is_empty() && !reset {
            return self.tg.text(
                chat,
                "Укажи тип улицы, например /street ул или /street все.",
            );
        }
        if let Some(bad) = kinds.iter().find(|k| !self.index.known_type(k)) {
            return self.tg.text(chat,&format!("Неизвестный тип улицы: {bad}. Например: /street ул пер, /street пр-д или /street все."));
        }
        let mut next = self.filters.clone();
        let reply = if kinds.is_empty() {
            next.remove(&user);
            "Поиск по всем типам улиц.".into()
        } else {
            next.insert(user, kinds.clone());
            format!("Поиск по типам: {}.", kinds.join(", "))
        };
        storage::save(&self.filter_path, &next)?;
        self.filters = next;
        if let Some(session) = self.sessions.get_mut(&user) {
            session.results.clear();
            session.offset = 0;
        }
        self.tg.text(chat, &reply)
    }
    fn formula(&mut self, chat: i64, user: i64, text: &str) -> Result<()> {
        let f = match Formula::parse(text) {
            Ok(f) => f,
            Err(e) => return self.tg.text(chat, &format!("Некорректная формула: {e}")),
        };
        self.tg.text(
            chat,
            &format!(
                "Принято. Нормализованная формула: {}\nИщу совпадения...",
                f.normalized
            ),
        )?;
        let mut seen = HashSet::new();
        let mut all = Vec::new();
        for code in &self.choices[&user] {
            for m in self.index.find_filtered(
                code,
                &f,
                0,
                self.filters
                    .get(&user)
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            ) {
                if seen.insert((
                    m.city.to_lowercase(),
                    m.street.to_lowercase(),
                    m.house.clone(),
                )) {
                    all.push(m);
                }
            }
        }
        let n = all.len();
        if n == 0 {
            self.sessions.remove(&user);
            return self.tg.text(chat, "Совпадений не найдено.");
        }
        let session = self.sessions.entry(user).or_default();
        session.results = all;
        session.offset = 0;
        self.page(chat, user, &f.normalized)?;
        self.tg.location_prompt(chat, n)
    }
    fn page(&mut self, chat: i64, user: i64, formula: &str) -> Result<()> {
        let Some(s) = self
            .sessions
            .get_mut(&user)
            .filter(|s| !s.results.is_empty())
        else {
            return self
                .tg
                .text(chat, "Нет активного поиска. Сначала отправь формулу.");
        };
        let total = s.results.len();
        if s.offset >= total {
            return self.tg.text(chat, "Больше результатов нет.");
        }
        let end = (s.offset + 50).min(total);
        let mut txt = format!("Найдено совпадений: {total}\n");
        if !formula.is_empty() {
            writeln!(txt, "Нормализованная формула: {formula}")?;
        }
        writeln!(
            txt,
            "Страница {}/{}:",
            s.offset / 50 + 1,
            total.div_ceil(50)
        )?;
        for m in &s.results[s.offset..end] {
            write!(
                txt,
                "- {}: {}, дом {}",
                m.city,
                m.street,
                sledopyt_addresses::house::display(&m.house)
            )?;
            if let Some(km) = m.km {
                write!(txt, " ({km:.1} км)")?;
            }
            txt.push('\n');
        }
        if end < total {
            txt.push_str("\nДля следующей страницы отправь /more");
        }
        self.tg.text(chat, &txt)?;
        s.offset = end;
        Ok(())
    }
    fn sort(&mut self, chat: i64, user: i64, auto: bool) -> Result<()> {
        let Some(origin) = self.sessions.get(&user).and_then(|s| s.location) else {
            return self.tg.location_prompt(chat, 50);
        };
        let s = self.sessions.get_mut(&user).unwrap();
        if s.results.is_empty() {
            return self.tg.text(chat,if auto{"Геопозиция сохранена. Теперь отправь формулу — результаты будут доступны для сортировки по расстоянию."}else{"Нет активного поиска. Сначала отправь формулу."});
        }
        let mut sorted = s.results.clone();
        if let Err(e) = self.geo.sort(&mut sorted, origin) {
            let label = if auto {
                "Геопозиция сохранена, но отсортировать по расстоянию не удалось"
            } else {
                "Не удалось отсортировать по расстоянию"
            };
            return self.tg.text(chat, &format!("{label}: {e}"));
        }
        s.results = sorted;
        s.offset = 0;
        self.tg.text(
            chat,
            if auto {
                "Готово: результаты автоматически отсортированы по расстоянию."
            } else {
                "Готово: результаты отсортированы по расстоянию."
            },
        )?;
        if let Some((n, url)) = geo::map_link(&s.results) {
            self.tg
                .text(chat, &format!("Карта ближайших точек ({n}):\n{url}"))?;
        } else {
            self.tg.text(
                chat,
                "Карту построить не удалось: не найдено координат для результатов.",
            )?;
        }
        self.page(chat, user, "")
    }
}
const START: &str = "Привет! Я бот Sledopyt Addresses.\n\n1) Найди город: /cityname <часть названия>, например /cityname москва\n2) Добавь 1+ города в поиск: /city <код>\n3) Проверь выбранные: /citylist\n4) Отправь формулу дома, например: 1 + 3*x2 - 4*x5 + \"б\"\n5) Для сортировки по расстоянию: /loc, затем /sortdistance\n\nКоманды: /cities, /cityname <текст>, /city <код>, /citylist, /cityclear, /street, /more, /loc, /sortdistance, /help";
const HELP: &str = "Формула поддерживает:\n- целые числа\n- переменные x1, x2, x3 ...\n- операции + и -\n- умножение коэффициента на xN (например 4*x2)\n- суффикс буквой: + \"б\"\n\nПример: 1 + 3*x2 - 4*x5 + \"б\"\n\nНомер дома может состоять из нескольких формул: дом X3+1, корп. X5+3; 12/3; 12/3к2стр1; 7 лит. А. Косая черта разделяет части номера. Числа в названии улицы читаются словами: 9 Мая → Девятого Мая (X2 = 6), 5-й Донской → Пятый Донской. Тип улицы в отсчёт не входит.\n\n/street ул пер — фильтр по типам, /street все — снять. Пр — проезд и проспект, пр-д и пр-кт выбираются отдельно.\n\nГорода:\n- поиск: /cityname <подстрока>\n- добавить в выбор: /city <код>\n- список выбора: /citylist\n- очистить выбор: /cityclear\n\nРасстояния:\n- отправить геопозицию: /loc\n- отсортировать текущую выдачу по расстоянию: /sortdistance";
const CITIES: &str = "Городов очень много, поэтому используй поиск по подстроке:\n/cityname <часть названия>\n\nПример:\n/cityname москва\n\nЯ предложу до 50 вариантов с кодами для /city <код>.";

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        thread,
    };

    #[test]
    fn chat_from_legacy_state_through_distance_and_clear() -> Result<()> {
        let temp = tempfile::tempdir()?;
        // Empty KLADR tables with valid headers; a GAR fixture supplies the streets.
        for (table, fields) in [
            ("KLADR.DBF", &["CODE", "NAME", "SOCR"][..]),
            ("STREET.DBF", &["CODE", "NAME", "SOCR"]),
            ("DOMA.DBF", &["CODE", "NAME"]),
        ] {
            let n = fields.len();
            let header_len = 32 + 32 * n + 1;
            let mut file = vec![0u8; header_len];
            file[0] = 3;
            file[8..10].copy_from_slice(&(header_len as u16).to_le_bytes());
            file[10..12].copy_from_slice(&(1 + n as u16).to_le_bytes());
            for (i, key) in fields.iter().enumerate() {
                let pos = 32 + i * 32;
                file[pos..pos + key.len()].copy_from_slice(key.as_bytes());
                file[pos + 11] = b'C';
                file[pos + 16] = 1;
            }
            file[header_len - 1] = 13;
            fs::write(temp.path().join(table), file)?;
        }
        let overlay = temp.path().join("overlay.json");
        let streets: Vec<_> = (0..51)
            .map(|i| json!({"name":format!("Арбат {i}"),"type":"ул","houses":["1","1"]}))
            .collect();
        fs::write(
            &overlay,
            serde_json::to_vec(
                &json!({"regions":[{"code":"gar77-1","name":"Москва","socr":"г","streets":streets}]}),
            )?,
        )?;
        let index = Index::load(temp.path(), Some(&overlay))?;
        let state = temp.path().join("state.json");
        fs::write(&state, r#"{"7":"gar77-1"}"#)?;
        let cache = temp.path().join("cache.json");
        let cache_data: HashMap<_, _> = (0..51)
            .map(|i| {
                (
                    format!("москва, арбат {i} улица, 1, россия"),
                    json!({"found":true,"coord":{"lat":55.0,"lon":37.0+i as f64/100.}}),
                )
            })
            .collect();
        fs::write(&cache, serde_json::to_vec(&cache_data)?)?;
        let geo = Geocoder::new(cache, "test".into(), String::new())?;
        let mut app = Bot::new("unused", index, geo, state.clone())?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        app.tg.base = format!("http://{}", listener.local_addr()?);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let events = sent.clone();
        let server = thread::spawn(move || -> std::io::Result<()> {
            for stream in listener.incoming() {
                let mut stream = stream?;
                let mut r = BufReader::new(&stream);
                let mut header = String::new();
                r.read_line(&mut header)?;
                if header.starts_with("GET /done") {
                    break;
                }
                let mut size = 0;
                loop {
                    header.clear();
                    r.read_line(&mut header)?;
                    if header == "\r\n" {
                        break;
                    }
                    if let Some((k, v)) = header.split_once(':') {
                        if k.eq_ignore_ascii_case("content-length") {
                            size = v.trim().parse().unwrap();
                        }
                    }
                }
                let mut body = vec![0; size];
                r.read_exact(&mut body)?;
                events
                    .lock()
                    .unwrap()
                    .push(serde_json::from_slice::<Value>(&body).unwrap());
                let response = r#"{"ok":true,"result":{}}"#;
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                )?;
            }
            Ok(())
        });
        let handle = |app: &mut Bot, txt: &str, loc| {
            app.handle(Message {
                chat: Peer { id: 7 },
                from: Some(Peer { id: 7 }),
                text: txt.into(),
                location: loc,
            })
        };
        for text in [
            "/start",
            "/help",
            "/cities",
            "/cityname москва",
            "/city gar77-1",
            "/citylist",
            "1",
            "/more",
            "/more",
            "/loc",
        ] {
            handle(&mut app, text, None)?;
        }
        handle(
            &mut app,
            "",
            Some(Location {
                latitude: 55.,
                longitude: 37.,
            }),
        )?;
        handle(&mut app, "/sortdistance", None)?;
        handle(&mut app, "/street ул", None)?;
        assert_eq!(storage::choices(&app.filter_path)?[&7], ["улица"]);
        handle(&mut app, "/street нет-такого", None)?;
        assert_eq!(storage::choices(&app.filter_path)?[&7], ["улица"]);
        handle(&mut app, "/street все", None)?;
        assert!(!storage::choices(&app.filter_path)?.contains_key(&7));
        handle(&mut app, "/cityclear", None)?;
        handle(&mut app, "/city gar77-1", None)?;
        assert_eq!(storage::choices(&state)?[&7], ["gar77-1"]);
        let bodies = sent.lock().unwrap();
        assert!(
            bodies
                .iter()
                .any(|b| b["text"].as_str().unwrap().contains("Страница 2/2"))
        );
        assert!(
            bodies
                .iter()
                .any(|b| b["text"] == "Больше результатов нет.")
        );
        assert!(
            bodies
                .iter()
                .any(|b| b["reply_markup"]["keyboard"][0][0]["request_location"] == true)
        );
        assert!(
            bodies
                .iter()
                .any(|b| b["text"].as_str().unwrap().contains("https://geojson.io/"))
        );
        assert!(
            bodies
                .iter()
                .any(|b| b["text"].as_str().unwrap().contains("(0.0 км)"))
        );
        assert!(bodies.iter().all(|b| b["chat_id"] == 7));
        drop(bodies);
        let (_, address) = app.tg.base.split_once("//").unwrap();
        std::net::TcpStream::connect(address)?.write_all(b"GET /done HTTP/1.0\r\n\r\n")?;
        server.join().unwrap()?;
        Ok(())
    }
}
