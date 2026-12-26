#!/bin/sh
set -eu
umask 077
# Refuse to overwrite an existing installation, even on concurrent first runs.
set -C
password=$(openssl rand -hex 20)'Aa1!'
key=$(openssl rand -hex 32)
printf 'CLOUDNOTES_PASSWORD=%s\nCLOUDNOTES_KEY=%s\n' "$password" "$key" > .env
echo '已生成 .env。请单独备份此文件。CLOUDNOTES_PASSWORD 为 admin 首次登录密码，首次进入后请另设主密码。'
