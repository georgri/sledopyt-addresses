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

#[derive(Clone)]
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
    fn guide(&self, chat: i64, html: &'static str) -> Result<()> {
        self.request::<Value>("sendMessage", json!({
            "chat_id": chat,
            "text": html,
            "parse_mode": "HTML",
        }))?;
        Ok(())
    }
    fn keyboard(&self, chat: i64, text: &str, rows: Vec<Vec<Value>>) -> Result<()> {
        self.request::<Value>("sendMessage",json!({"chat_id":chat,"text":text,"reply_markup":{"keyboard":rows,"resize_keyboard":true,"one_time_keyboard":true}}))?;
        Ok(())
    }
    fn location_prompt(&self, chat: i64, count: usize) -> Result<()> {
        self.keyboard(chat,&format!("Хочешь отсортировать найденные адреса по расстоянию от текущего местоположения?\nОценка времени: около {} сек. (геокодирование через OpenStreetMap)\nНажми кнопку ниже, чтобы отправить геопозицию. После получения геопозиции сортировка начнётся автоматически. /cancel остановит поиск координат, /sortdistance повторит сортировку.",count.max(1)),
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

enum Event {
    Updates(Vec<Update>, std::sync::mpsc::Sender<()>),
    Sorted {
        user: i64,
        chat: i64,
        id: u64,
        results: Result<Vec<Address>>,
    },
}
pub struct Bot {
    index: Index,
    geo: std::sync::Arc<Geocoder>,
    runtime: tokio::runtime::Runtime,
    events: std::sync::mpsc::Sender<Event>,
    inbox: std::sync::mpsc::Receiver<Event>,
    jobs: HashMap<i64, (u64, tokio::task::JoinHandle<()>)>,
    next_job: u64,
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
        let (events, inbox) = std::sync::mpsc::channel();
        Ok(Self {
            index,
            geo: std::sync::Arc::new(geo),
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()?,
            events,
            inbox,
            jobs: HashMap::new(),
            next_job: 0,
            tg,
            path,
            choices,
            filters,
            filter_path,
            sessions: HashMap::new(),
        })
    }
    pub fn run(&mut self) {
        let tg = self.tg.clone();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let mut offset = 0;
            let mut ready = false;
            loop {
                let updates: Vec<Update> =
                    match tg.request("getUpdates", json!({"timeout":60,"offset":offset})) {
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
                if let Some(last) = updates.last() {
                    offset = last.update_id + 1;
                } else {
                    continue;
                }
                // Confirm the batch with Telegram only after processing all its commands.
                let (ack, done) = std::sync::mpsc::channel();
                if events.send(Event::Updates(updates, ack)).is_err() || done.recv().is_err() {
                    break;
                }
            }
        });
        while let Ok(event) = self.inbox.recv() {
            self.dispatch(event);
        }
    }
    fn dispatch(&mut self, event: Event) {
        match event {
            Event::Updates(updates, ack) => {
                for u in updates {
                    if let Some(m) = u.message {
                        if let Err(e) = self.handle(m) {
                            eprintln!("handle message: {e}");
                        }
                    }
                }
                let _ = ack.send(());
            }
            Event::Sorted {
                user,
                chat,
                id,
                results,
            } => {
                if self.jobs.get(&user).is_some_and(|p| p.0 == id) {
                    self.jobs.remove(&user);
                    if let Err(e) = self.finish_sort(chat, user, results) {
                        eprintln!("sort reply: {e}");
                    }
                }
            }
        }
    }
    fn stop_sort(&mut self, user: i64) -> bool {
        if let Some((_, job)) = self.jobs.remove(&user) {
            job.abort();
            true
        } else {
            false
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
            "/start" | "/help" => self.tg.guide(chat, HELP),
            "/examples" => self.tg.guide(chat, EXAMPLES),
            "/formulas" => self.tg.guide(chat, FORMULAS),
            "/cities" => self.tg.guide(chat, CITIES),
            "/cityname" if arg.is_empty() => self.tg.text(
                chat,
                "Напиши название после команды, например /cityname Москва или /cityname Зеленог.",
            ),
            "/cityname" => self.suggest(chat, arg),
            "/city" => self.add(chat, user, arg),
            "/street" => self.street_filter(chat, user, arg),
            "/citylist" => {
                let Some(codes) = self.choices.get(&user) else {
                    return self.tg.text(
                        chat,
                        "Список выбранных городов пуст. Отправь /cityname Москва и нажми кнопку нужного города.",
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
                self.stop_sort(user);
                self.choices = next;
                self.sessions.remove(&user);
                self.tg.text(chat, "Список выбранных городов очищен. Чтобы начать снова, отправь /cityname Москва или укажи свой город.")
            }
            "/cancel" => {
                let msg = if self.stop_sort(user) {
                    "Поиск координат отменён. Список адресов сохранён."
                } else {
                    "Поиск координат сейчас не запущен."
                };
                self.tg.text(chat, msg)
            }
            "/more" => self.page(chat, user, ""),
            "/loc" => self.tg.location_prompt(chat, 1),
            "/sortdistance" => self.sort(chat, user, false),
            _ if text.starts_with('/') => self
                .tg
                .text(chat, "Такой команды нет. /help покажет примеры."),
            _ if !self.choices.contains_key(&user) && Formula::parse(text).is_ok() => {
                self.tg.text(chat, FIRST_CITY)
            }
            _ if !self.choices.contains_key(&user) => self.suggest(chat, text),
            _ => self.formula(chat, user, text),
        }
    }
    fn suggest(&self, chat: i64, query: &str) -> Result<()> {
        let list = self.index.city_search(query, 50);
        if list.is_empty() {
            return self.tg.text(
                chat,
                "Город не найден. Попробуй часть названия, например /cityname Зеленог.",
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
            return self.tg.text(chat, "Укажи код после команды. Например, /city 77000000000 выберет Москву. Узнать код своего города можно через /cityname.");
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
                "Эти города уже выбраны. Теперь отправь формулу, например X2. /citylist покажет текущий список.",
            );
        }
        if storage::save(&self.path, &next).is_err() {
            return self.tg.text(chat, "Не удалось сохранить выбор города");
        }
        self.stop_sort(user);
        self.choices = next;
        self.sessions.remove(&user);
        self.tg.text(chat,&format!("Добавлено городов: {}.\nТеперь выбрано: {total}.\nПоиск будет идти по выбранным городам и их дочерним кодам.\nТеперь отправь формулу отдельным сообщением, например X2 или дом X3+1, корп. X5+3. /citylist покажет выбранные города.",total-before))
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
        self.stop_sort(user);
        self.filters = next;
        if let Some(session) = self.sessions.get_mut(&user) {
            session.results.clear();
            session.offset = 0;
        }
        self.tg.text(
            chat,
            &format!("{reply} Теперь отправь формулу, например X2."),
        )
    }
    fn formula(&mut self, chat: i64, user: i64, text: &str) -> Result<()> {
        if ["дом с литерой", "с литерой", "дом с литерою"]
            .contains(&text.trim().to_lowercase().as_str())
        {
            return self.tg.text(chat,"Укажи номер или формулу перед словами «с литерой». Например, дом 12 с литерой или дом X2+1 с литерой. Для конкретной буквы подойдёт 12А.");
        }
        let f = match Formula::parse(text) {
            Ok(f) => f,
            Err(_) => return self.tg.text(chat, "Не удалось прочитать формулу. Введи только номер или выражение, например X2+1, 12/3 или дом X3+1, корп. X5+3. Ещё примеры — /help."),
        };
        self.stop_sort(user);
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
            return self.tg.text(chat, "Совпадений не найдено. Проверь города через /citylist и типы улиц через /street. Чтобы искать по всем типам, отправь /street все и повтори формулу.");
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
            return self.tg.text(
                chat,
                "Пока нет списка адресов. Выбери город и отправь формулу, например X2.",
            );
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
                "- {}: {}, {}",
                m.city,
                m.street,
                sledopyt_addresses::house::address_label(&m.house)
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
            return self.tg.text(chat,if auto{"Геопозиция сохранена. Теперь отправь формулу — результаты будут доступны для сортировки по расстоянию."}else{"Пока нет списка адресов. Выбери город и отправь формулу, например X2."});
        }
        let mut sorted = s.results.clone();
        self.stop_sort(user);
        self.tg.text(
            chat,
            "Ищу координаты. Можно продолжать пользоваться ботом. /cancel остановит поиск.",
        )?;
        self.next_job += 1;
        let id = self.next_job;
        let geo = self.geo.clone();
        let events = self.events.clone();
        let job = self.runtime.spawn(async move {
            let results = geo.sort(&mut sorted, origin).await.map(|()| sorted);
            let _ = events.send(Event::Sorted {
                user,
                chat,
                id,
                results,
            });
        });
        self.jobs.insert(user, (id, job));
        Ok(())
    }
    fn finish_sort(&mut self, chat: i64, user: i64, results: Result<Vec<Address>>) -> Result<()> {
        let sorted = match results {
            Ok(v) => v,
            Err(e) => {
                return self.tg.text(
                    chat,
                    &format!("Не удалось получить координаты: {e}. Повторить — /sortdistance."),
                );
            }
        };
        let Some(s) = self.sessions.get_mut(&user) else {
            return Ok(());
        };
        s.results = sorted;
        s.offset = 0;
        self.tg.text(chat, "Адреса отсортированы по расстоянию.")?;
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
const HELP: &str = "<b>Как найти дом по формуле</b>

<b>1. Выбери город</b>
Отправь <code>/cityname Москва</code>, подставив город соревнования. Нажми кнопку с его кодом.

<b>2. Отправь формулу</b>
Попробуй <code>X2</code> отдельным сообщением. Бот проверит вторую букву в названии каждой улицы. Например, «9 Мая» читается как «Девятого Мая». Вторая буква — Е, шестая в алфавите. Значит, на этой улице ищем дом 6.

<b>Подсказка к формулам</b>
<code>X1</code>, <code>X2</code> — номера первой и второй букв в алфавите с Ё.
<code>N</code> — число букв в названии. Для Донской <code>N-1</code> даёт 6. Пробелы, дефисы и тип улицы пропускаем.

<b>Что ещё можно сделать</b>
/examples — записать корпус, дробь или литеру
/formulas — посмотреть примеры вычислений
/cities — выбрать район или тип улицы
/more — показать ещё 50 адресов
/loc — найти ближайшие к тебе адреса
/cancel — остановить поиск координат";

const EXAMPLES: &str = "<b>Как записать номер дома</b>
Скопируй подходящий пример и отправь его одним сообщением.

<b>Дом и корпус</b>
<code>дом X3+1, корп. X5+3</code>
Для 5-го Донского проезда берём слово «Пятый». Т — 20-я буква алфавита, Й — 11-я. Получается дом 21, корпус 14.

<b>Дом с дробью</b>
<code>X2/3</code> — вычислить число до черты, после черты оставить 3.
<code>X2 с дробным номером</code> — подойдёт любой знаменатель.
По запросу <code>5</code> бот также покажет 5/2, если он есть в базе.

<b>Дом с буквой</b>
<code>12 с литерой</code> — подойдут 12А, 12Б и другие буквы.
<code>12А</code> — нужна именно А.

<b>Если известна только часть адреса</b>
<code>корпус X1-X4</code> — вычислить корпус при любом номере дома.
<code>X6-2 с номером корпуса</code> — вычислить дом и найти его корпуса.
<code>владение X2</code> — искать владение.

Если номер уже известен, отправь его целиком, например <code>12/3к2стр1</code>.

/formulas — примеры вычислений
/help — к началу";

const FORMULAS: &str = r#"<b>Как записать вычисление</b>

<b>Действия и скобки</b>
<code>2*X1+1</code> — удвоить номер первой буквы и прибавить 1.
<code>(X3-X2)*2</code> — сначала вычесть, затем умножить.
<code>X3:2</code> — разделить на 2. Знак ÷ тоже подходит. Косая черта в <code>12/3</code> разделяет части адреса.
<code>N+3, корп. 1</code> — прибавить 3 к длине названия и искать корпус 1.

<b>Буквы из другого слова</b>
<code>Чкалов → X1+N</code>
Ч — 25-я буква алфавита, в фамилии 6 букв. Бот ищет дом 31 на всех выбранных улицах.

<b>Кратность и литера</b>
<code>Дорожная → кратно X3+1, литера X5</code>
Третья буква — Р (18), пятая — Ж. Подойдут дома с номером, кратным 19, и литерой Ж.
<code>X1 + "б"</code> — приписать Б к вычисленному номеру дома.

/examples — примеры номеров домов
/help — к началу"#;

const CITIES: &str = "<b>Где искать</b>

<b>Город, район или посёлок</b>
<code>/cityname Москва</code> — найти по названию. Для посёлка попробуй <code>/cityname Кратово</code>, для района — <code>/cityname раменский</code>.
Нажми кнопку с нужным кодом. Можно добавить несколько мест по очереди. Если код уже известен, отправь его сразу, например <code>/city 77000000000</code> для Москвы.

/citylist — где сейчас идёт поиск
/cityclear — очистить список

<b>Тип улицы</b>
<code>/street ул пер</code> — улицы и переулки
<code>/street пр-д</code> — только проезды
<code>/street пр-кт</code> — только проспекты
<code>/street все</code> — искать по всем типам

/street покажет текущий фильтр. После его изменения отправь формулу ещё раз.

/help — к началу";

const FIRST_CITY: &str = "Сначала выбери город. Отправь /cityname Москва и нажми кнопку нужного города. Затем отправь формулу, например X2.";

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
                &json!({"regions":[{"code":"gar77-1","name":"Москва","socr":"г","streets":streets},{"code":"gar50-2","name":"Раменское г","socr":"г","streets":[{"name":"Мира","type":"ул","houses":["1"]}]},{"code":"gar50-3","name":"Кратово дп","socr":"дп","streets":[{"name":"Мира","type":"ул","houses":["1"]}]}]}),
            )?,
        )?;
        let index = Index::load(temp.path(), Some(&overlay))?;
        assert_eq!(index.city_search("раменский", 5)[0].0, "gar50-2");
        assert_eq!(index.city_search("кратово", 5)[0].0, "gar50-3");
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
        let stalled = TcpListener::bind("127.0.0.1:0")?;
        let (entered, wait_request) = std::sync::mpsc::channel();
        let (closed, wait_closed) = std::sync::mpsc::channel();
        let mut geo = Geocoder::new(cache, "test".into(), String::new())?;
        geo.set_test_endpoint(format!("http://{}", stalled.local_addr()?));
        let stalled_server = thread::spawn(move || -> std::io::Result<()> {
            let (mut client, _) = stalled.accept()?;
            client.set_read_timeout(Some(Duration::from_secs(8)))?;
            let mut reader = BufReader::new(&mut client);
            loop {
                let mut h = String::new();
                reader.read_line(&mut h)?;
                if h == "\r\n" {
                    break;
                }
            }
            entered.send(()).unwrap();
            let mut b = [0u8; 1];
            let eof = reader.read(&mut b);
            closed.send(matches!(eof, Ok(0)) || matches!(eof,Err(ref e) if e.kind()==std::io::ErrorKind::ConnectionReset)).unwrap();
            Ok(())
        });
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
            "/examples",
            "/formulas",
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
        let finished = app.inbox.recv_timeout(Duration::from_secs(5))?;
        app.dispatch(finished);
        handle(&mut app, "/sortdistance", None)?;
        handle(&mut app, "/cancel", None)?;
        assert!(app.jobs.is_empty());
        let cached = app.sessions[&7].results[0].clone();
        let mut unknown = cached.clone();
        unknown.house = "314159".into();
        app.sessions.get_mut(&7).unwrap().results = vec![unknown];
        app.sort(7, 7, false)?;
        wait_request.recv_timeout(Duration::from_secs(5))?;
        // A second player can use commands and even finish a cached geocode while the first HTTP request is stuck.
        app.handle(Message {
            chat: Peer { id: 8 },
            from: Some(Peer { id: 8 }),
            text: "/help".into(),
            location: None,
        })?;
        let second = app.sessions.entry(8).or_default();
        second.results = vec![cached];
        second.location = Some((55., 37.));
        app.sort(8, 8, false)?;
        while app.jobs.contains_key(&8) {
            let ev = app.inbox.recv_timeout(Duration::from_secs(5))?;
            app.dispatch(ev);
        }
        assert!(app.jobs.contains_key(&7));
        handle(&mut app, "/cancel", None)?;
        assert!(wait_closed.recv_timeout(Duration::from_secs(4))?);
        stalled_server.join().unwrap()?;
        assert!(app.jobs.is_empty());
        assert_eq!(app.sessions[&7].results[0].house, "314159");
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
        for guide in [HELP, EXAMPLES, FORMULAS, CITIES] {
            assert!(bodies.iter().any(|b| {
                b["chat_id"] == 7 && b["text"] == guide && b["parse_mode"] == "HTML"
            }));
            assert!(guide.encode_utf16().count() <= 4096);
        }
        let snippets = regex::Regex::new(r"<code>([^<]+)</code>")?;
        for guide in [HELP, EXAMPLES, FORMULAS] {
            for snippet in snippets.captures_iter(guide) {
                let input = &snippet[1];
                if !input.starts_with('/') {
                    Formula::parse(input)
                        .unwrap_or_else(|e| panic!("invalid help example {input}: {e}"));
                }
            }
        }
        for example in ["/city 77000000000", "12/3к2стр1", "Пятый", "/street все"] {
            assert!(
                bodies
                    .iter()
                    .any(|b| b["text"].as_str().is_some_and(|s| s.contains(example)))
            );
        }
        assert!(
            bodies
                .iter()
                .all(|b| b["chat_id"] == 7 || b["chat_id"] == 8)
        );
        assert!(bodies.iter().any(|b| {
            b["chat_id"] == 8
                && b["text"]
                    .as_str()
                    .is_some_and(|s| s.contains("Карта ближайших"))
        }));
        drop(bodies);
        let (_, address) = app.tg.base.split_once("//").unwrap();
        std::net::TcpStream::connect(address)?.write_all(b"GET /done HTTP/1.0\r\n\r\n")?;
        server.join().unwrap()?;
        Ok(())
    }
}
