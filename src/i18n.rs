//! Tiny built-in i18n: English (default) and Polish.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    En,
    Pl,
}

impl Lang {
    pub fn label(self) -> &'static str {
        match self {
            Lang::En => "EN",
            Lang::Pl => "PL",
        }
    }

    pub fn toggled(self) -> Lang {
        match self {
            Lang::En => Lang::Pl,
            Lang::Pl => Lang::En,
        }
    }
}

/// Translation table: `(key, English, Polish)`.
pub const TABLE: &[(&str, &str, &str)] = &[
    ("connections", "Connections", "Połączenia"),
    ("new_connection", "New connection", "Nowe połączenie"),
    ("edit", "Edit", "Edytuj"),
    ("delete", "Delete", "Usuń"),
    ("connect", "Connect", "Połącz"),
    ("disconnect", "Disconnect", "Rozłącz"),
    ("connected_to", "Connected to", "Połączono z"),
    ("not_connected", "Not connected. Pick a connection on the left.", "Brak połączenia. Wybierz połączenie po lewej."),
    ("schema", "Schema", "Schemat"),
    ("refresh", "Refresh", "Odśwież"),
    ("database", "Database", "Baza danych"),
    ("tables", "Tables", "Tabele"),
    ("views", "Views", "Widoki"),
    ("columns", "Columns", "Kolumny"),
    ("indexes", "Indexes", "Indeksy"),
    ("preview", "Preview data", "Podgląd danych"),
    ("run", "Run", "Uruchom"),
    ("run_all", "Run all", "Uruchom całość"),
    ("run_selection", "Run selection", "Uruchom zaznaczenie"),
    ("cancel", "Cancel", "Anuluj"),
    ("history", "History", "Historia"),
    ("clear_history", "Clear history", "Wyczyść historię"),
    ("export_csv", "Export CSV", "Eksport CSV"),
    ("export_json", "Export JSON", "Eksport JSON"),
    ("copy_cell", "Copy cell", "Kopiuj komórkę"),
    ("copy_row", "Copy row", "Kopiuj wiersz"),
    ("copy_column", "Copy column", "Kopiuj kolumnę"),
    ("rows", "rows", "wierszy"),
    ("truncated", "truncated at the row limit", "ucięto na limicie wierszy"),
    ("affected", "rows affected", "wierszy zmienionych"),
    ("page", "Page", "Strona"),
    ("prev", "Previous", "Poprzednia"),
    ("next", "Next", "Następna"),
    ("read_only", "Read-only", "Tylko odczyt"),
    ("read_only_on", "READ-ONLY", "TYLKO ODCZYT"),
    ("read_write", "READ-WRITE", "ODCZYT I ZAPIS"),
    ("name", "Name", "Nazwa"),
    ("engine", "Engine", "Silnik"),
    ("host", "Host", "Host"),
    ("port", "Port", "Port"),
    ("db_or_file", "Database / file", "Baza / plik"),
    ("user", "User", "Użytkownik"),
    ("password", "Password", "Hasło"),
    ("password_kept", "leave empty to keep the stored password", "zostaw puste, aby zachować zapisane hasło"),
    ("tls", "TLS", "TLS"),
    ("ca_cert", "CA certificate (optional)", "Certyfikat CA (opcjonalnie)"),
    ("timeout", "Timeout (s)", "Limit czasu (s)"),
    ("test_connection", "Test connection", "Testuj połączenie"),
    ("testing", "Testing...", "Testowanie..."),
    ("save", "Save", "Zapisz"),
    ("close", "Close", "Zamknij"),
    ("test_ok", "Connection OK", "Połączenie działa"),
    ("technical_details", "Technical details", "Szczegóły techniczne"),
    ("step_dns", "Resolve host name", "Rozpoznanie nazwy hosta"),
    ("step_tcp", "Open TCP connection", "Połączenie TCP"),
    ("step_login", "Log in (TLS + credentials)", "Logowanie (TLS + dane)"),
    ("step_file", "Open database file", "Otwarcie pliku bazy"),
    ("secrets_in", "Passwords are stored in", "Hasła są przechowywane w"),
    ("backend_keyring", "the OS keyring", "systemowym pęku kluczy"),
    ("backend_vault", "an encrypted file (no keyring found)", "zaszyfrowanym pliku (brak pęku kluczy)"),
    ("unlock_title", "Unlock the password vault", "Odblokuj skarbiec haseł"),
    ("unlock_hint", "Master password for the encrypted vault:", "Hasło główne zaszyfrowanego skarbca:"),
    ("unlock", "Unlock", "Odblokuj"),
    ("sql_editor", "SQL editor", "Edytor SQL"),
    ("running", "Running...", "Wykonywanie..."),
    ("done_in", "done in", "gotowe w"),
    ("theme_dark", "Dark", "Ciemny"),
    ("theme_light", "Light", "Jasny"),
    ("language", "Language", "Język"),
    ("empty_results", "No results yet. Write a query and press Ctrl+Enter.", "Brak wyników. Wpisz zapytanie i naciśnij Ctrl+Enter."),
    ("no_connections", "No saved connections yet.", "Brak zapisanych połączeń."),
    ("confirm_delete", "Delete this connection and its stored password?", "Usunąć to połączenie i zapisane hasło?"),
    ("yes", "Yes", "Tak"),
    ("no", "No", "Nie"),
    ("blocked", "Blocked", "Zablokowano"),
    ("copied", "Copied", "Skopiowano"),
    ("saved_to", "Saved to", "Zapisano w"),
    (
        "shortcut_hint",
        "Ctrl+Enter runs the selection, or everything if nothing is selected",
        "Ctrl+Enter uruchamia zaznaczenie albo całość, gdy nic nie zaznaczono",
    ),
];

/// Look up a UI string. Unknown keys return the key itself (visible, not fatal).
pub fn tr(lang: Lang, key: &'static str) -> &'static str {
    for (k, en, pl) in TABLE {
        if *k == key {
            return if lang == Lang::Pl { pl } else { en };
        }
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn keys_are_unique_and_complete() {
        let mut seen = HashSet::new();
        for (k, en, pl) in TABLE {
            assert!(seen.insert(*k), "duplicate key {k}");
            assert!(!en.is_empty() && !pl.is_empty(), "empty translation for {k}");
        }
    }

    #[test]
    fn lookup_and_fallback() {
        assert_eq!(tr(Lang::En, "connect"), "Connect");
        assert_eq!(tr(Lang::Pl, "connect"), "Połącz");
        assert_eq!(tr(Lang::Pl, "no_such_key"), "no_such_key");
        assert_eq!(Lang::En.toggled(), Lang::Pl);
    }
}
