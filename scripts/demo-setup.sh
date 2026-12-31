#!/bin/sh
set -eu

HOME_DIR="${1:-/tmp/phpup-demo/home}"
PHPUP_ROOT="${HOME_DIR}/.phpup"

rm -rf "${PHPUP_ROOT}" "${HOME_DIR}/app"
mkdir -p \
  "${PHPUP_ROOT}/versions" \
  "${PHPUP_ROOT}/cache/distfiles" \
  "${PHPUP_ROOT}/logs" \
  "${PHPUP_ROOT}/tmp/build-8.4.12-old" \
  "${HOME_DIR}/app/src"

seed_version() {
  ver="$1"
  built_at="$2"
  exts_toml="$3"
  ini_toml="$4"
  vdir="${PHPUP_ROOT}/versions/${ver}"

  mkdir -p "${vdir}/bin" "${vdir}/sbin" "${vdir}/etc/conf.d" "${vdir}/var/run" "${vdir}/var/log"

  cat > "${vdir}/bin/php" <<EOF
#!/bin/sh
case "\${1:-}" in
  -v)
    echo "PHP ${ver} (cli) (built: ${built_at}) (NTS)"
    echo "Copyright (c) The PHP Group"
    echo "Zend Engine v4.${ver#8.}"
    ;;
  -m)
    printf '%s\n' Core ctype curl date dom exif fileinfo filter gd hash iconv intl json libxml mbstring mysqli mysqlnd openssl pcntl PDO pdo_mysql pdo_pgsql pdo_sqlite Phar posix readline redis Reflection session SimpleXML sockets sodium SPL sqlite3 standard tokenizer xml xmlreader xmlwriter zip zlib
    ;;
  -r)
    echo "${ver}"
    ;;
  *)
    echo "PHP ${ver} (cli)"
    ;;
esac
EOF
  chmod +x "${vdir}/bin/php"

  cat > "${vdir}/sbin/php-fpm" <<EOF
#!/bin/sh
echo "PHP ${ver} (fpm-fcgi) (built: ${built_at})"
EOF
  chmod +x "${vdir}/sbin/php-fpm"

  cat > "${vdir}/manifest.toml" <<EOF
name = "${ver}"
version = "${ver}"
installed_at = "${built_at}"
profile = "default"
sapis = ["cli", "fpm"]
variants = ["bcmath", "bz2", "calendar", "ctype", "curl", "dom", "exif", "fileinfo", "filter", "gd", "iconv", "intl", "mbstring", "mysql", "opcache", "openssl", "pcntl", "pdo", "pgsql", "phar", "posix", "readline", "session", "simplexml", "sockets", "sodium", "sqlite", "tokenizer", "xml", "xmlreader", "xmlwriter", "zip", "zlib"]
disabled_variants = []
configure_args = []
production_ini = false
static_build = false

[source]
type = "release"
version = "${ver}"
url = "https://www.php.net/distributions/php-${ver}.tar.xz"

[env]

[ini]
${ini_toml}
${exts_toml}
EOF
}

seed_version "8.4.12" "2026-12-18T14:22:00Z" '
[[extensions]]
name = "redis"
spec = "redis@6.4.0"
version = "6.4.0"
source = "pecl"
zend = false
enabled = true
ini_file = "20-redis.ini"
configure_args = []

[[extensions]]
name = "xdebug"
spec = "xdebug@3.4.5"
version = "3.4.5"
source = "pecl"
zend = true
enabled = false
ini_file = "90-xdebug.ini.disabled"
configure_args = []
' 'memory_limit = "512M"
upload_max_filesize = "64M"'

seed_version "8.3.28" "2026-11-29T09:15:00Z" '
[[extensions]]
name = "redis"
spec = "redis@6.4.0"
version = "6.4.0"
source = "pecl"
zend = false
enabled = true
ini_file = "20-redis.ini"
configure_args = []
' 'memory_limit = "512M"'

seed_version "8.2.29" "2026-09-12T18:40:00Z" '' ''

ln -sfn "${PHPUP_ROOT}/versions/8.4.12" "${PHPUP_ROOT}/current"
printf '8.4.12\n' > "${PHPUP_ROOT}/default"

cat > "${HOME_DIR}/app/composer.json" <<'EOF'
{
  "name": "acme/billing-api",
  "require": {
    "php": "8.3.*",
    "ext-redis": "*"
  }
}
EOF

# Sparse placeholder files so `phpup clean --all --dry-run` shows realistic sizes.
truncate -s 13M "${PHPUP_ROOT}/cache/distfiles/php-8.4.12.tar.xz"
truncate -s 12M "${PHPUP_ROOT}/cache/distfiles/php-8.3.28.tar.xz"
truncate -s 840K "${PHPUP_ROOT}/logs/8.4.12.log"
truncate -s 48M "${PHPUP_ROOT}/tmp/build-8.4.12-old/placeholder"
printf '{"fetched_at":"2026-12-31T12:00:00Z","releases":[]}\n' > "${PHPUP_ROOT}/cache/releases.json"
