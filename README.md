# Łącznik

**Szybki, bezpieczny, natywny klient baz danych napisany w Rust.**
*A fast, secure, native desktop database client written in Rust.*

![Łącznik: widok główny](docs/screenshots/01-main-dark.png)

> **English summary.** Łącznik ("the connector") is a desktop database client for PostgreSQL,
> MySQL/MariaDB, Microsoft SQL Server and SQLite. It has a connection manager whose passwords never
> touch the config file (OS keyring, with an Argon2id + XChaCha20-Poly1305 encrypted-file fallback),
> a "test connection" that explains failures in plain language (wrong password, unreachable host,
> TLS mismatch, timeout), a schema browser, an SQL editor with syntax highlighting, cancellation,
> a virtualised results grid that copes with 100k rows, CSV/JSON export, query history, and a
> per-connection **read-only mode enforced by an SQL parser** (and by the server session where the
> engine supports it). The UI is English with a Polish toggle and a dark/light theme; there is also a
> small CLI. It is a portfolio piece, rebuilt in Rust from my first Python/Tkinter "DB connector".
> Quick start: `cargo run --release --bin lacznik-gui -- --demo`.

## Po co to powstało

To jest drugie wcielenie mojej pierwszej aplikacji: małego łącznika do baz w Pythonie i Tkinterze
(`App_LogDB`, `CheckPing`). Tamta aplikacja miała jedno prawdziwe zadanie: **sprawdzić, czy da się
połączyć z bazą, i powiedzieć dlaczego się nie da**. Reszta (hasła w polu tekstowym, błąd jako surowy
wyjątek sterownika, brak trybu tylko do odczytu) była dziełem początkującego. Łącznik zachowuje ten
rdzeń i robi go porządnie:

| Python / Tkinter (pierwowzór) | Łącznik (Rust) |
|---|---|
| `psycopg2`, `pyodbc`, `ibm_db`; sterowniki do ręcznej instalacji | `sqlx` i `tiberius`, jeden plik wykonywalny, bez bibliotek systemowych baz |
| błąd = traceback sterownika | błąd = diagnoza w krokach (DNS, TCP, TLS + logowanie) i podpowiedź po polsku lub angielsku |
| hasło wpisywane w oknie, bez magazynu | hasło w systemowym pęku kluczy albo w szyfrowanym pliku |
| tylko połączenie i ping | przeglądarka schematu, edytor SQL, siatka wyników, eksport, historia |
| jedno okno, jeden wątek | asynchroniczny rdzeń (`tokio`), anulowanie zapytań, GUI nie zamarza |

## Funkcje

- **Menedżer połączeń**: PostgreSQL, MySQL/MariaDB, SQL Server, SQLite; profile w pliku
  `config.toml`; opcje TLS (`disable`, `prefer`, `require`, `verify-ca`, `verify-full`, własny CA).
- **Test połączenia** w trzech krokach z czasami: rozpoznanie nazwy, TCP, TLS + logowanie, a potem
  klasyfikacja błędu (zły użytkownik/hasło, nieznany host, odmowa połączenia, host nieosiągalny,
  timeout, niezgodność TLS, brak bazy, brak uprawnień, błąd składni).
- **Przeglądarka schematu**: bazy, schematy, tabele, widoki, kolumny (klucz główny, NOT NULL, typ),
  indeksy; podgląd danych tabeli ze stronicowaniem i liczbą wszystkich wierszy.
- **Edytor SQL**: podświetlanie składni, uruchom zaznaczenie / całość (Ctrl+Enter), anulowanie
  długiego zapytania, historia zapytań.
- **Siatka wyników**: wirtualizowana (rysuje tylko widoczne wiersze), sprawdzona na 100 000 wierszach;
  zaznaczanie komórki, kopiowanie komórki / wiersza / kolumny (Ctrl+C lub menu), eksport CSV i JSON.
- **Tryb tylko do odczytu** per połączenie (domyślnie włączony dla nowych profili).
- **GUI natywne** (egui/eframe, bez webview), motyw ciemny i jasny, interfejs angielski z przełącznikiem
  na polski.
- **CLI**: `lacznik test <profil>`, `lacznik query <profil> "<sql>" --csv`.

## Model bezpieczeństwa

**Hasła.** Plik konfiguracyjny nie zawiera pól na hasła (test `round_trip_has_no_password_field`
pilnuje tego). Hasło trafia do:

1. **systemowego pęku kluczy** (`keyring`: Secret Service na Linuksie, Keychain, Menedżer poświadczeń),
   pod usługą `lacznik` i kluczem równym losowemu identyfikatorowi profilu; albo, gdy pęku nie ma,
2. **szyfrowanego pliku** `vault.json`: klucz 256 bit z hasła głównego przez **Argon2id** (19 MiB,
   2 przebiegi, 1 ścieżka; parametry zapisane w pliku), całość mapy sekretów zapieczętowana
   **XChaCha20-Poly1305** z losowym 24-bajtowym nonce, świeżym przy każdym zapisie; nagłówek jest
   uwierzytelniany (AAD), więc zmiana pliku lub złe hasło kończy się błędem, nie śmieciami.
   Uprawnienia pliku `0600`.

Wymuszenie backendu: `LACZNIK_SECRETS=vault` lub `keyring`. Hasło główne: pole w GUI, zmienna
`LACZNIK_MASTER_PASSWORD` albo pytanie w terminalu.

**Tryb tylko do odczytu.** Dwie niezależne warstwy:

1. *Parser.* Skrypt jest parsowany (`sqlparser`), a nie sprawdzany napisem. Dozwolone są wyłącznie
   `SELECT` (z CTE, `UNION`, `VALUES`), `SHOW`, `EXPLAIN` (bez `ANALYZE`), opis tabeli. Odrzucane:
   wszystko inne, `SELECT ... INTO`, `FOR UPDATE`, modyfikujące CTE, `EXPLAIN ANALYZE`, `PRAGMA`,
   `SET`. Reguła jest **zamknięta w razie wątpliwości**: czego nie da się sparsować, tego nie
   wykonujemy. W trybie tylko do odczytu wykonywane są instrukcje *po* parsowaniu, więc to, co
   sprawdzono, jest tym, co poleci do bazy (`SELECT 1; DROP TABLE t` jest blokowane w całości).
2. *Sesja serwera* (głębia obrony, gdyby parser się mylił): PostgreSQL
   `default_transaction_read_only`, MySQL/MariaDB `SET SESSION TRANSACTION READ ONLY`, SQLite plik
   otwarty `read_only` + `PRAGMA query_only`. Testy integracyjne sprawdzają, że serwer rzeczywiście
   odmawia zapisu z pominięciem parsera. SQL Server nie ma takiego przełącznika sesji, więc tam
   chroni tylko parser.

Znane ograniczenie: parser nie wie, że funkcja o niewinnej nazwie może mieć skutki uboczne
(np. wywołanie funkcji użytkownika w `SELECT`); na PostgreSQL i MySQL łapie to warstwa sesji.

**TLS.** Pięć trybów jak w `libpq`. `require` szyfruje bez weryfikacji certyfikatu (chroni przed
podsłuchem, nie przed podszyciem), `verify-ca` i `verify-full` weryfikują łańcuch, a `verify-full`
także nazwę hosta; własny CA wskazuje pole *CA certificate*. Niezgodność TLS jest zgłaszana osobnym,
zrozumiałym błędem. Uwaga: dla SQL Server `verify-ca` zachowuje się jak `verify-full`, bo sterownik nie
pozwala pominąć sprawdzania nazwy.

**Reszta.** Eksport CSV neutralizuje formuły arkuszy (`=`, `+`, `@` na początku komórki dostaje
apostrof). Identyfikatory generowane przez aplikację są cytowane per silnik. Każda operacja używa
własnego, krótkożyjącego połączenia (patrz niżej).

## Architektura

```
src/
  model.rs      Profile, DbKind, TlsMode, Cell, QueryOutput, TableInfo
  config.rs     config.toml (profile + ustawienia, bez sekretów)
  secrets.rs    SecretStore: KeyringStore | VaultStore (Argon2id + XChaCha20-Poly1305)
  error.rs      DbError + klasyfikacja i objaśnienia PL/EN
  guard.rs      parser tylko do odczytu (sqlparser, fail-closed)
  script.rs     dzielenie skryptów (cudzysłowy, komentarze, $tag$)
  dialect.rs    SQL własny aplikacji: cytowanie, introspekcja, stronicowanie
  driver/       trait Driver + postgres.rs, mysql.rs, mssql.rs, sqlite.rs
  session.rs    Session: guard + wykonanie + schemat + podgląd; test_connection
  export.rs     CSV (RFC 4180) i JSON
  history.rs    historia zapytań (JSONL)
  i18n.rs       tabela EN/PL
  gui/          egui: aplikacja, motyw, podświetlanie SQL, skrypt zrzutów ekranu
  bin/          lacznik (CLI), lacznik-gui
```

Wspólny interfejs:

```rust
#[async_trait]
pub trait Driver: Send + Sync {
    fn kind(&self) -> DbKind;
    async fn run(&self, sql: &str, opts: RunOptions, cancel: &CancellationToken) -> Result<QueryOutput, DbError>;
    async fn ping(&self) -> Result<ServerInfo, DbError>;
}
```

PostgreSQL, MySQL/MariaDB i SQLite używają `sqlx`, SQL Server używa `tiberius` (rustls). Cały rdzeń to
biblioteka (`lacznik`), a CLI i GUI są cienkimi nakładkami. GUI wysyła pracę do runtime `tokio` i
odbiera wyniki kanałem, więc interfejs nigdy nie czeka na sieć.

**Decyzje projektowe, o które warto zapytać**

- *Połączenie na operację.* Każde wykonanie otwiera własne połączenie. Dzięki temu anulowanie jest
  proste i niezawodne: drugie połączenie wysyła `pg_cancel_backend` / `KILL QUERY` / `KILL spid`, a
  sesja tylko do odczytu nie może zostać „opuszczona". Cena: stan sesji (tabele tymczasowe,
  `BEGIN` bez `COMMIT`) nie przechodzi między uruchomieniami.
- *Wartości jako tekst serwera.* Dla PostgreSQL i MySQL wyniki idą protokołem tekstowym, a komórka
  zachowuje dokładny zapis serwera (np. `NUMERIC` bez utraty precyzji); liczby są oznaczone, więc
  siatka wyrównuje je do prawej.
- *Limit wierszy.* Domyślnie 200 000 wierszy na zapytanie (`truncated` w wyniku); to chroni pamięć.

## Obsługiwane bazy

| Silnik | Sterownik | Zweryfikowane na żywo | Anulowanie |
|---|---|---|---|
| PostgreSQL | sqlx | tak (postgres:16) | `pg_cancel_backend` |
| MySQL / MariaDB | sqlx | tak (MariaDB 11; MySQL nie testowany) | `KILL QUERY` |
| SQL Server | tiberius | tak (2022) | `KILL spid` |
| SQLite | sqlx | tak | porzucenie zapytania (kooperacyjnie) |

## Uruchomienie

Wymagania: Rust (edycja 2024), na Linuksie biblioteki systemowe okna (X11 lub Wayland) i OpenGL.

```bash
# GUI z danymi demo (tymczasowa konfiguracja, fikcyjna księgarnia w SQLite; niczego nie dotyka)
cargo run --release --bin lacznik-gui -- --demo

# zwykłe GUI
cargo run --release --bin lacznik-gui

# CLI
cargo run --release --bin lacznik -- add moja-baza --kind postgres --host db.example --database app --user ja --password-stdin
cargo run --release --bin lacznik -- test moja-baza
cargo run --release --bin lacznik -- query moja-baza "SELECT * FROM books LIMIT 5" --csv
cargo run --release --bin lacznik -- demo /tmp/ksiegarnia.db      # baza demo + profil tylko do odczytu
```

Pliki: konfiguracja w `~/.config/lacznik/`, historia w `~/.local/share/lacznik/`; zmienna
`LACZNIK_HOME` przenosi wszystko do jednego katalogu.

## Testy

```bash
cargo test                      # szybkie: testy jednostkowe + SQLite + CLI, bez Dockera
scripts/it.sh                   # + PostgreSQL, MariaDB, SQL Server w jednorazowych kontenerach
scripts/it.sh pg mariadb        # wybrane silniki
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

`scripts/it.sh` startuje kontenery `lacznik-it-*` związane z `127.0.0.1`, na losowych portach, z
wygenerowanymi hasłami, i **zawsze** je usuwa po zakończeniu. Testy żywe są bramkowane zmiennymi
`LACZNIK_IT_<SILNIK>_PORT/_PASSWORD`; bez nich pomijają się i `cargo test` zostaje szybki.

Zestaw na żywo sprawdza dla każdego silnika: test połączenia, zły użytkownik/hasło, odmowę połączenia,
nieznany host, zachowanie TLS, tryb tylko do odczytu (parser i sesja serwera), typy i polskie znaki,
schemat (PK, indeksy, widoki), stronicowanie, 100 000 wierszy, limit wierszy, zapis, anulowanie.

## Zrzuty ekranu

Zrobione skryptem (`lacznik-gui --screenshots docs/screenshots`) z renderera egui, na danych demo
(fikcyjna księgarnia), bez dotykania prawdziwych baz.

| | |
|---|---|
| ![](docs/screenshots/02-connection-test-error.png) | ![](docs/screenshots/03-read-only-block.png) |
| ![](docs/screenshots/04-100k-rows.png) | ![](docs/screenshots/05-light-polish.png) |

## Znane ograniczenia

- Brak edycji danych w siatce, brak automatycznego uzupełniania SQL, jedna zakładka edytora.
- Anulowanie w SQLite jest kooperacyjne: interfejs wraca od razu, ale wątek roboczy kończy bieżący krok.
- Schemat ładowany jest w całości dla bieżącej bazy; na bardzo dużych instancjach to wolne.
- Eksport zapisuje do ścieżki wpisanej w oknie (bez natywnego okna wyboru pliku).
- IBM Db2 z pierwowzoru nie jest wspierany.

## Licencja

MIT, zobacz [LICENSE](LICENSE). Projekt portfolio; dane demo są zmyślone.
