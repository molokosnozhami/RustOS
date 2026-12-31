#!/usr/bin/env bash
# No paths accepted. This script never formats or populates the target.
set -euo pipefail
cd "$(dirname "$0")/.."
machine=q35
cpus=4
mode=82
display=(-display none)
for opt; do
    case "$opt" in
        ata) machine=pc; cpus=1 ;;
        sata) machine=q35; cpus=4 ;;
        --gui) mode=81; display=() ;;
        *) echo "usage: ./tools/install-lab.sh [sata|ata] [--gui]" >&2; exit 2 ;;
    esac
done
mkdir -p target
work=$(mktemp -d target/lab.XXXXXXXX)
for v in 2 1; do
    RUSTOS_RELEASE=$v ./tools/build-usb-live.sh
    cp --reflink=auto target/rust-usb.img "$work/live$v"
    printf '%b' "\\x$mode" | dd of="$work/live$v" bs=1 count=1 seek=509 conv=notrunc status=none
done
truncate -s 16M "$work/empty"
echo "Стенд: $work — пустой диск 16 МиБ, порт 0. Выход из QEMU: Ctrl+A, затем x в терминале."
echo "Live: install → install plan 0 → команда с кодом. В графике: Alt+I."
echo "После обновления: install confirm в основной оболочке. Без подтверждения следующая загрузка вернёт старую версию."
selection=1
while [[ $selection != q ]]; do
    args=()
    case "$selection" in
        1|2) args=(-device qemu-xhci,id=u -drive "file=$work/live$selection,format=raw,if=none,id=kit"
                  -device usb-storage,drive=kit,bus=u.0,port=1,bootindex=1) ;;
        b) ;;
        *) echo 'Неизвестный режим' ;;
    esac
    if [[ $selection == [12b] ]];then
        qemu-system-x86_64 -machine "$machine" -smp "$cpus" -m 512M -nic none \
            -drive "file=$work/empty,if=none,id=test,format=raw" \
            -device "ide-hd,drive=test,bus=ide.0,unit=0,serial=R09RW-${work##*.}" \
            "${args[@]}" "${display[@]}" -monitor none -serial mon:stdio
    fi
    read -r -p 'b: диск без USB | 1: Live v1 | 2: Live v2 | q: конец > ' selection
done
echo "Одноразовые образы оставлены в $work"
