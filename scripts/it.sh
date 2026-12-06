#!/usr/bin/env bash
# Integration tests against throw-away Docker databases.
#
#   scripts/it.sh            # PostgreSQL + MariaDB + SQL Server + SQLite
#   scripts/it.sh pg mariadb # only some engines
#
# Containers are named lacznik-it-*, bound to 127.0.0.1 on random free ports, use
# freshly generated passwords, and are always removed on exit (even on failure).
# Nothing else on the machine is touched.
set -euo pipefail
cd "$(dirname "$0")/.."
. "$HOME/.cargo/env" 2>/dev/null || true

ENGINES=("$@")
[ ${#ENGINES[@]} -eq 0 ] && ENGINES=(pg mariadb mssql)
STARTED=()

cleanup() {
  for c in "${STARTED[@]:-}"; do
    [ -n "$c" ] && docker rm -f "$c" >/dev/null 2>&1 && echo "removed $c"
  done
}
trap cleanup EXIT

rand() { head -c 24 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 20; }
port_of() { docker port "$1" "$2/tcp" | head -1 | sed 's/.*://'; }

for e in "${ENGINES[@]}"; do
  case "$e" in
    pg)
      pw="Pg$(rand)"; name=lacznik-it-pg
      docker run -d --name "$name" -e POSTGRES_PASSWORD="$pw" -p 127.0.0.1::5432 postgres:16-alpine >/dev/null
      STARTED+=("$name")
      until docker exec "$name" psql -h 127.0.0.1 -U postgres -c 'select 1' >/dev/null 2>&1; do sleep 1; done
      export LACZNIK_IT_PG_PORT="$(port_of $name 5432)" LACZNIK_IT_PG_PASSWORD="$pw"
      ;;
    mariadb)
      pw="Ma$(rand)"; name=lacznik-it-mariadb
      docker run -d --name "$name" -e MARIADB_ROOT_PASSWORD="$pw" -e MARIADB_DATABASE=shop -p 127.0.0.1::3306 mariadb:11 >/dev/null
      STARTED+=("$name")
      until docker exec "$name" mariadb -h127.0.0.1 -uroot -p"$pw" -e 'select 1' >/dev/null 2>&1; do sleep 1; done
      export LACZNIK_IT_MARIADB_PORT="$(port_of $name 3306)" LACZNIK_IT_MARIADB_PASSWORD="$pw"
      ;;
    mssql)
      pw="Ms1!$(rand)"; name=lacznik-it-mssql
      docker run -d --name "$name" -e ACCEPT_EULA=Y -e MSSQL_SA_PASSWORD="$pw" -p 127.0.0.1::1433 mcr.microsoft.com/mssql/server:2022-latest >/dev/null
      STARTED+=("$name")
      until docker logs "$name" 2>&1 | grep -q "SQL Server is now ready for client connections"; do sleep 2; done
      export LACZNIK_IT_MSSQL_PORT="$(port_of $name 1433)" LACZNIK_IT_MSSQL_PASSWORD="$pw"
      ;;
    *) echo "unknown engine: $e" >&2; exit 2 ;;
  esac
  echo "started $name on 127.0.0.1:$(port_of $name "$([ $e = pg ] && echo 5432 || ([ $e = mariadb ] && echo 3306 || echo 1433))")"
done

cargo test --test live -- --nocapture --test-threads=1
