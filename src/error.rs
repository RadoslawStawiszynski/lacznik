//! Error type and the human-friendly classification of connection failures.
//!
//! The original Python app only ever showed a raw driver exception. The point of
//! this module is the opposite: turn `Os { code: 111 }` into "nothing is listening
//! on that port" plus a hint on what to check.

use crate::i18n::Lang;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    AuthFailed,
    UnknownHost,
    ConnectionRefused,
    HostUnreachable,
    Timeout,
    TlsMismatch,
    DatabaseNotFound,
    PermissionDenied,
    Syntax,
    ReadOnlyBlocked,
    Cancelled,
    FileNotFound,
    Other,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{kind:?}: {detail}")]
pub struct DbError {
    pub kind: ErrorKind,
    /// The raw driver message (kept for the "technical details" line).
    pub detail: String,
}

/// A user-facing explanation: a one-line title and a hint on how to fix it.
#[derive(Debug, Clone, PartialEq)]
pub struct Explanation {
    pub title: &'static str,
    pub hint: &'static str,
}

impl DbError {
    pub fn new(kind: ErrorKind, detail: impl Into<String>) -> Self {
        DbError { kind, detail: detail.into() }
    }

    pub fn other(detail: impl Into<String>) -> Self {
        DbError::new(ErrorKind::Other, detail)
    }

    pub fn cancelled() -> Self {
        DbError::new(ErrorKind::Cancelled, "query cancelled")
    }

    pub fn timeout(what: &str) -> Self {
        DbError::new(ErrorKind::Timeout, format!("{what}: timed out"))
    }

    pub fn explain(&self, lang: Lang) -> Explanation {
        explain(self.kind, lang)
    }

    /// Classify from loosely-typed driver information.
    pub fn classify(code: Option<&str>, message: &str, io_kind: Option<io::ErrorKind>) -> DbError {
        DbError::new(classify(code, message, io_kind), message)
    }
}

/// Map driver-level information to an [`ErrorKind`].
///
/// `code` is the server error code (SQLSTATE for PostgreSQL, numeric for MySQL
/// and SQL Server), `message` the raw text, `io_kind` the OS-level kind when the
/// failure happened below the protocol.
pub fn classify(code: Option<&str>, message: &str, io_kind: Option<io::ErrorKind>) -> ErrorKind {
    let m = message.to_ascii_lowercase();

    if let Some(k) = io_kind {
        match k {
            io::ErrorKind::ConnectionRefused => return ErrorKind::ConnectionRefused,
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => return ErrorKind::Timeout,
            io::ErrorKind::NotFound => return ErrorKind::FileNotFound,
            io::ErrorKind::HostUnreachable | io::ErrorKind::NetworkUnreachable => {
                return ErrorKind::HostUnreachable;
            }
            _ => {}
        }
    }

    if let Some(c) = code {
        match c {
            // PostgreSQL SQLSTATE / MySQL / SQL Server numeric codes.
            "28P01" | "28000" | "1045" | "18456" | "18451" | "18452" => {
                return ErrorKind::AuthFailed;
            }
            "3D000" | "1049" | "4060" => return ErrorKind::DatabaseNotFound,
            "42501" | "1044" | "1142" | "1143" | "229" | "262" | "297" | "300" => {
                return ErrorKind::PermissionDenied;
            }
            "42601" | "1064" | "102" | "156" => return ErrorKind::Syntax,
            _ => {}
        }
    }

    const DNS: [&str; 6] = [
        "failed to lookup address",
        "name or service not known",
        "no such host",
        "nodename nor servname",
        "temporary failure in name resolution",
        "could not resolve",
    ];
    if DNS.iter().any(|p| m.contains(p)) {
        return ErrorKind::UnknownHost;
    }
    if m.contains("connection refused") {
        return ErrorKind::ConnectionRefused;
    }
    if m.contains("network is unreachable") || m.contains("no route to host") {
        return ErrorKind::HostUnreachable;
    }
    if m.contains("timed out") || m.contains("timeout") || m.contains("deadline has elapsed") {
        return ErrorKind::Timeout;
    }
    const TLS: [&str; 9] = [
        "tls",
        "ssl",
        "certificate",
        "handshake",
        "unknownissuer",
        "unknown ca",
        "notvalidforname",
        "peer",
        "encryption",
    ];
    if TLS.iter().any(|p| m.contains(p)) && !m.contains("syntax") {
        return ErrorKind::TlsMismatch;
    }
    if m.contains("password authentication failed")
        || m.contains("access denied for user")
        || m.contains("login failed")
        || m.contains("authentication failed")
    {
        return ErrorKind::AuthFailed;
    }
    if m.contains("unknown database")
        || (m.contains("database") && m.contains("does not exist"))
        || m.contains("cannot open database")
    {
        return ErrorKind::DatabaseNotFound;
    }
    if m.contains("permission denied") {
        return ErrorKind::PermissionDenied;
    }
    if m.contains("syntax error") || m.contains("you have an error in your sql syntax") {
        return ErrorKind::Syntax;
    }
    if m.contains("unable to open database file") || m.contains("no such file") {
        return ErrorKind::FileNotFound;
    }
    ErrorKind::Other
}

fn explain(kind: ErrorKind, lang: Lang) -> Explanation {
    let pl = lang == Lang::Pl;
    let (title, hint) = match kind {
        ErrorKind::AuthFailed => (
            ("Wrong user name or password", "Nieprawidłowy użytkownik lub hasło"),
            (
                "The server is reachable but rejected the credentials. Re-enter the password; also check that this user may log in from your address.",
                "Serwer odpowiada, ale odrzucił dane logowania. Wpisz hasło ponownie i sprawdź, czy ten użytkownik może logować się z Twojego adresu.",
            ),
        ),
        ErrorKind::UnknownHost => (
            ("Host name could not be resolved", "Nie udało się znaleźć adresu hosta"),
            (
                "DNS has no record for this name. Check the spelling, your VPN/DNS settings, or use an IP address.",
                "DNS nie zna tej nazwy. Sprawdź pisownię, ustawienia VPN/DNS albo użyj adresu IP.",
            ),
        ),
        ErrorKind::ConnectionRefused => (
            ("Connection refused", "Połączenie odrzucone"),
            (
                "The host answered, but nothing is listening on this port. Is the database running, and is the port number correct?",
                "Host odpowiada, ale nic nie nasłuchuje na tym porcie. Czy baza działa i czy numer portu jest poprawny?",
            ),
        ),
        ErrorKind::HostUnreachable => (
            ("Host is unreachable", "Host jest nieosiągalny"),
            (
                "There is no network route to the host. Check your network, VPN and firewall.",
                "Brak trasy sieciowej do hosta. Sprawdź sieć, VPN i zaporę.",
            ),
        ),
        ErrorKind::Timeout => (
            ("Connection timed out", "Przekroczono czas oczekiwania"),
            (
                "No answer within the timeout. A firewall silently dropping packets is the usual cause; also verify host and port.",
                "Brak odpowiedzi w limicie czasu. Zwykle winna jest zapora po cichu gubiąca pakiety; sprawdź też host i port.",
            ),
        ),
        ErrorKind::TlsMismatch => (
            ("TLS / encryption mismatch", "Niezgodność szyfrowania TLS"),
            (
                "The TLS settings do not match the server: it may not support TLS, may require it, or its certificate is not trusted. Try another TLS mode or provide the CA certificate.",
                "Ustawienia TLS nie pasują do serwera: może on nie obsługiwać TLS, wymagać go albo jego certyfikat nie jest zaufany. Zmień tryb TLS lub wskaż certyfikat CA.",
            ),
        ),
        ErrorKind::DatabaseNotFound => (
            ("Database does not exist", "Baza danych nie istnieje"),
            (
                "Login worked, but the database name is unknown to the server (or this user cannot open it).",
                "Logowanie się powiodło, ale serwer nie zna takiej bazy (albo ten użytkownik nie może jej otworzyć).",
            ),
        ),
        ErrorKind::PermissionDenied => (
            ("Permission denied", "Brak uprawnień"),
            (
                "The user is not allowed to do this. Ask the database administrator for the missing privilege.",
                "Użytkownik nie ma do tego uprawnień. Poproś administratora bazy o brakujące uprawnienie.",
            ),
        ),
        ErrorKind::Syntax => (
            ("SQL syntax error", "Błąd składni SQL"),
            (
                "The server could not parse the statement. Check the SQL near the position in the message.",
                "Serwer nie potrafi odczytać zapytania. Sprawdź SQL w miejscu wskazanym w komunikacie.",
            ),
        ),
        ErrorKind::ReadOnlyBlocked => (
            ("Blocked by read-only mode", "Zablokowane trybem tylko do odczytu"),
            (
                "This connection is read-only: only SELECT-style statements are allowed. Turn read-only off in the connection settings if you really intend to change data.",
                "To połączenie jest tylko do odczytu: dozwolone są tylko zapytania typu SELECT. Wyłącz tryb tylko do odczytu w ustawieniach połączenia, jeśli naprawdę chcesz zmieniać dane.",
            ),
        ),
        ErrorKind::Cancelled => (
            ("Cancelled", "Anulowano"),
            ("The statement was stopped by you.", "Zapytanie zostało przerwane przez Ciebie."),
        ),
        ErrorKind::FileNotFound => (
            ("Database file not found", "Nie znaleziono pliku bazy"),
            (
                "The path does not exist or is not readable. Check the file path.",
                "Ścieżka nie istnieje lub nie można jej odczytać. Sprawdź ścieżkę pliku.",
            ),
        ),
        ErrorKind::Other => (
            ("Unexpected database error", "Nieoczekiwany błąd bazy danych"),
            (
                "See the technical details below.",
                "Szczegóły techniczne znajdziesz poniżej.",
            ),
        ),
    };
    if pl {
        Explanation { title: title.1, hint: hint.1 }
    } else {
        Explanation { title: title.0, hint: hint.0 }
    }
}

impl From<sqlx::Error> for DbError {
    fn from(e: sqlx::Error) -> Self {
        match &e {
            sqlx::Error::Database(db) => {
                let code = db.code().map(|c| c.to_string());
                DbError::classify(code.as_deref(), db.message(), None)
            }
            sqlx::Error::Io(io_err) => DbError::classify(None, &io_err.to_string(), Some(io_err.kind())),
            sqlx::Error::Tls(t) => DbError::new(ErrorKind::TlsMismatch, t.to_string()),
            sqlx::Error::PoolTimedOut => DbError::new(ErrorKind::Timeout, e.to_string()),
            _ => DbError::classify(None, &e.to_string(), None),
        }
    }
}

impl From<tiberius::error::Error> for DbError {
    fn from(e: tiberius::error::Error) -> Self {
        use tiberius::error::Error as E;
        match &e {
            E::Io { kind, message } => DbError::classify(None, message, Some(*kind)),
            E::Tls(m) => DbError::new(ErrorKind::TlsMismatch, m.clone()),
            E::Server(t) => DbError::classify(Some(&t.code().to_string()), t.message(), None),
            _ => DbError::classify(None, &e.to_string(), None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(code: Option<&str>, msg: &str, io: Option<io::ErrorKind>) -> ErrorKind {
        classify(code, msg, io)
    }

    #[test]
    fn wrong_password_across_engines() {
        assert_eq!(k(Some("28P01"), "password authentication failed for user \"x\"", None), ErrorKind::AuthFailed);
        assert_eq!(k(Some("1045"), "Access denied for user 'root'@'172.17.0.1'", None), ErrorKind::AuthFailed);
        assert_eq!(k(Some("18456"), "Login failed for user 'sa'.", None), ErrorKind::AuthFailed);
        assert_eq!(k(None, "Login failed for user 'sa'.", None), ErrorKind::AuthFailed);
    }

    #[test]
    fn network_failures() {
        assert_eq!(k(None, "x", Some(io::ErrorKind::ConnectionRefused)), ErrorKind::ConnectionRefused);
        assert_eq!(k(None, "Connection refused (os error 111)", None), ErrorKind::ConnectionRefused);
        assert_eq!(k(None, "failed to lookup address information: Name or service not known", None), ErrorKind::UnknownHost);
        assert_eq!(k(None, "x", Some(io::ErrorKind::TimedOut)), ErrorKind::Timeout);
        assert_eq!(k(None, "connect timed out", None), ErrorKind::Timeout);
        assert_eq!(k(None, "Network is unreachable (os error 101)", None), ErrorKind::HostUnreachable);
    }

    #[test]
    fn tls_problems() {
        assert_eq!(k(None, "error communicating with database: invalid peer certificate: UnknownIssuer", None), ErrorKind::TlsMismatch);
        assert_eq!(k(None, "server does not support TLS", None), ErrorKind::TlsMismatch);
        assert_eq!(k(None, "received fatal alert: HandshakeFailure", None), ErrorKind::TlsMismatch);
    }

    #[test]
    fn database_and_permissions() {
        assert_eq!(k(Some("3D000"), "database \"nope\" does not exist", None), ErrorKind::DatabaseNotFound);
        assert_eq!(k(Some("1049"), "Unknown database 'nope'", None), ErrorKind::DatabaseNotFound);
        assert_eq!(k(Some("4060"), "Cannot open database \"nope\" requested by the login.", None), ErrorKind::DatabaseNotFound);
        assert_eq!(k(Some("42501"), "permission denied for table t", None), ErrorKind::PermissionDenied);
        assert_eq!(k(Some("42601"), "syntax error at or near \"selec\"", None), ErrorKind::Syntax);
        assert_eq!(k(None, "boom", None), ErrorKind::Other);
    }

    #[test]
    fn explanations_exist_in_both_languages() {
        for kind in [
            ErrorKind::AuthFailed,
            ErrorKind::UnknownHost,
            ErrorKind::ConnectionRefused,
            ErrorKind::HostUnreachable,
            ErrorKind::Timeout,
            ErrorKind::TlsMismatch,
            ErrorKind::DatabaseNotFound,
            ErrorKind::PermissionDenied,
            ErrorKind::Syntax,
            ErrorKind::ReadOnlyBlocked,
            ErrorKind::Cancelled,
            ErrorKind::FileNotFound,
            ErrorKind::Other,
        ] {
            let en = explain(kind, Lang::En);
            let pl = explain(kind, Lang::Pl);
            assert!(!en.title.is_empty() && !en.hint.is_empty());
            assert_ne!(en.title, pl.title, "{kind:?} not translated");
        }
    }
}
