#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")"

machine=q35
disk="SATA / AHCI"
live=false
usb=false
usbmodel=ohci
usbmode=2
cpus=${RUSTOS_CPUS:-$(nproc)}
display=(-display none)
custom=
video=0
nic=(-nic none)
audio=()
platform=()
while (($#)); do
    opt=$1
    shift
    if [[ $opt == --net && $# -gt 0 ]]; then
        opt=--net=$1
        shift
    fi
    case "$opt" in
        sata) machine=q35; disk="SATA / AHCI" ;;
        ata)  machine=pc;  disk="ATA / IDE" ;;
        --live) live=true ;;
        --usb) usb=true; live=true ;;
        --usb=*) usb=true; live=true; usbmodel=${opt#--usb=} ;;
        --diagnostic) usb=true; live=true; usbmode=3 ;;
        --menu) usb=true; live=true; usbmode=0; display=() ;;
        --cpus=*) cpus=${opt#--cpus=} ;;
        --gui|--gui=1024x768) video=1 ;;
        --gui=800x600) video=2 ;;
        --gui=1024x768x16) video=3 ;;
        --gui=800x600x16) video=4 ;;
        --vga) display=() ;;
        --rdrand) platform=(-cpu qemu64,+rdrand -rtc base=utc) ;;
        --net=none) nic=(-nic none) ;;
        --net=user) nic=(-netdev user,id=lan,ipv6=off -device e1000,netdev=lan,romfile=) ;;
        --sound) audio=(-device AC97) ;;
        --sound=none) audio=(-audiodev none,id=pcm,out.frequency=48000 -device AC97,audiodev=pcm) ;;
        --sound=wav:*)
            capture=${opt#--sound=wav:}
            [[ $capture == *.wav && $capture != *,* && ! -e $capture && ! -L $capture ]] ||
                { echo "Для записи укажи новый файл .wav без запятой." >&2; exit 2; }
            audio=(-audiodev "wav,id=pcm,path=$capture,out.frequency=48000" -device AC97,audiodev=pcm) ;;
        --image=*) custom=${opt#--image=} ;;
        *) echo "Использование: ./run.sh [sata|ata] [--live|--usb[=ohci|uhci|ehci|ich9|xhci] [--menu|--diagnostic]] [--cpus=N] [--vga] [--gui[=800x600|1024x768]] [--net user|none] [--sound[=none|=wav:FILE]] [--rdrand] [--image=FILE]" >&2; exit 2 ;;
    esac
done

[[ $cpus =~ ^[1-9][0-9]*$ ]] || exit 2
if $usb; then
    [[ -z $custom && $video -le 1 ]] || { echo "USB Live: только штатный образ и --gui без выбора разрешения" >&2; exit 2; }
    if ((video)); then usbmode=1; display=(); fi
    source tools/usb-model.sh
    usb_model "$usbmodel"
    if [[ ! -s target/rust-usb.img ]]; then ./tools/build-usb-live.sh; fi
    image=$(mktemp target/usb-session.XXXXXXXX)
    trap 'rm -f -- "$image"' EXIT
    cp --reflink=auto target/rust-usb.img "$image"
    printf '%b' "\\x$(printf '%02x' "$((128+usbmode))")" | dd of="$image" bs=1 seek=509 count=1 conv=notrunc status=none
    echo "RustOS USB Live | $usbmodel | 512 MiB | Изменения в RAM до перезагрузки. Выход: Ctrl+A, x"
    qemu-system-x86_64 -machine "$machine,i8042=off" -m 512M -smp "$cpus" "${platform[@]}" "${nic[@]}" "${audio[@]}" \
        "${controllers[@]}" -drive "file=$image,format=raw,if=none,id=stick" \
        -device usb-storage,id=flash,bus=u.0,port=1,drive=stick,bootindex=1 \
        -device "$keyboard" -device "$pointer" \
        "${display[@]}" -monitor none -serial mon:stdio
    exit
fi
if ((video)) && [[ -z $custom ]]; then live=true; fi
known_volume() {
    printf RUSTFS02 | cmp -s -i 65536:0 -n 8 "$1" - ||
        printf RUSTFS03 | cmp -s -i 65536:0 -n 8 "$1" -
}

template=target/rust-os.img
if [[ -n $custom ]]; then
    [[ -f $custom && ! -L $custom && $custom != *,* ]] || exit 2
    exec 9<"$(dirname -- "$custom")"
    flock -n 9 || { echo "Диск уже открыт." >&2; exit 1; }
    known_volume "$custom" || { echo "Ожидался RustFS v2/v3" >&2; exit 2; }
    template=$custom
elif [[ ! -s $template ]] || { ! $live && [[ ! -x target/mkfs ]]; } ||
   ! known_volume "$template" ||
   ! printf RUSTLDR2 | cmp -s -i 520:0 -n 8 "$template" -; then
    ./tools/build-image.sh
fi

if $live; then
    image=$(mktemp target/session.XXXXXXXX)
    trap 'rm -f -- "$image"' EXIT
    cp --reflink=auto "$template" "$image"
    echo "Live — файлы сохраняются только до выхода из QEMU."
elif [[ -n $custom ]]; then
    image=$custom
    echo "Тестовый диск без обновления ядра — $image"
else
    umask 077
    mkdir -p .rustos
    exec 9<.rustos
    flock -n 9 || { echo "Диск уже открыт, для второго запуска доступен --live." >&2; exit 1; }
    image=.rustos/disk.img
    if [[ ! -e $image && ! -L $image ]]; then
        fresh=$(mktemp .rustos/new.XXXXXXXX)
        trap 'rm -f -- "$fresh"' EXIT
        cp --reflink=auto "$template" "$fresh"
        sync "$fresh"
        mv -T -- "$fresh" "$image"
        trap - EXIT
        sync .rustos
    fi
    if [[ ! -f $image || -L $image ]]; then
        echo "Ожидался обычный файл $image" >&2
        exit 1
    fi
    if printf RUSTFS01 | cmp -s -i 65536:0 -n 8 "$image" -; then
        # Import under the launcher lock. Keep the original inode as a backup
        # and publish only after re-mounting and comparing all imported files.
        fresh=$(mktemp .rustos/v2.XXXXXXXX)
        trap 'rm -f -- "$fresh"' EXIT
        target/mkfs "$fresh" --from-v1 "$image"
        target/mkfs "$fresh" --install-system "$template"
        dd if="$template" of="$fresh" bs=512 count=128 conv=notrunc,fsync status=none
        backup=.rustos/disk-v1.img
        if [[ -L $backup || ! "$image" -ef "$backup" ]]; then
            ln -T -- "$image" "$backup"
        fi
        mv -T -- "$fresh" "$image"
        trap - EXIT
        sync .rustos
        echo "Исходный диск сохранён в $backup"
    fi
    # Validate geometry independently of the current template's size.
    sectors=$(od -An -tu8 -j65544 -N8 "$image")
    image_size=$(stat -c %s "$image")
    if ! known_volume "$image" ||
       (( sectors < 181 || sectors > (1 << 48) || sectors * 512 != image_size )); then
        echo "Неизвестный образ .rustos/disk.img. Содержимое оставлено без изменений." >&2
        exit 1
    fi
    # The kernel can change without changing either loader stage.
    if ! cmp -s -n 65536 "$template" "$image" ||
       ! target/mkfs "$image" --check-system "$template"; then
        # Only publish after verifying both the file and the boot sectors.
        fresh=$(mktemp .rustos/upgrade.XXXXXXXX)
        trap 'rm -f -- "$fresh"' EXIT
        cp --reflink=auto --sparse=always "$image" "$fresh"
        target/mkfs "$fresh" --install-system "$template"
        if ! cmp -s -n 65536 "$template" "$fresh"; then
            dd if="$template" of="$fresh" bs=512 count=128 conv=notrunc,fsync status=none
            cmp -n 65536 "$template" "$fresh"
        fi
        mv -T -- "$fresh" "$image"
        trap - EXIT
        sync .rustos
    fi
    echo "Постоянный диск — $image"
fi

if ((video)); then
    if ! printf RUSTLDR2 | cmp -s -i 520:0 -n 8 "$image" - ||
       ! cmp -s -n 509 "$template" target/rust-os.img; then
        echo 'Сначала обнови загрузчик на отдельной копии образа.' >&2
        exit 1
    fi
    display=()
    printf '%b' "\\0$video" | dd of="$image" bs=1 seek=509 count=1 conv=notrunc status=none
fi
echo "RustOS | 512 MiB | $disk | Выход из QEMU — Ctrl+A, затем x"
qemu-system-x86_64 -machine "$machine" -m 512M -smp "$cpus" "${platform[@]}" "${nic[@]}" "${audio[@]}" \
    -drive "file=$image,format=raw,if=ide,index=0" \
    "${display[@]}" -monitor none -serial mon:stdio
