#!/bin/sh
set -eu
umask 077
# Refuse to overwrite an existing installation, even on concurrent first runs.
set -C
case "${1:-.env}" in
  .env|cloudnotes.env) output=${1:-.env} ;;
  *) echo '用法 sh init-web.sh [.env|cloudnotes.env]' >&2; exit 2 ;;
esac
if [ -e .env ] || [ -L .env ] || [ -e cloudnotes.env ] || [ -L cloudnotes.env ]; then
    echo '已存在 .env 或 cloudnotes.env。请保留原安装密钥，勿重复初始化。' >&2
    exit 1
fi
password=$(openssl rand -hex 20)'Aa1!'
key=$(openssl rand -hex 32)
test "${#password}" = 44
test "${#key}" = 64
printf 'CLOUDNOTES_PASSWORD=%s\nCLOUDNOTES_KEY=%s\n' "$password" "$key" > "$output"
echo "已生成 ${output}。请单独备份此文件。CLOUDNOTES_PASSWORD 为 admin 首次登录密码。登录后请设置 6 位 PIN，并离线保存只显示一次的 24 个恢复词。"
