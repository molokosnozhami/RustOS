# QEMU-only, no passthrough. The disk goes on u.0:1 in all profiles.
usb_model(){
    local v=2 kb=u.0,port=2 mouse=u.0,port=3
    case "$1" in
        ohci) controllers=(-device pci-ohci,id=u) ;;
        uhci)
            controllers=(-device piix3-usb-uhci,id=u -device piix4-usb-uhci,id=aux)
            mouse=aux.0,port=1
            v=1 ;;
        ehci) controllers=(-device usb-ehci,id=u) ;;
        ich9)
            controllers=(-device ich9-usb-ehci1,id=u,addr=1d.7
                -device ich9-usb-uhci1,masterbus=u.0,firstport=0,addr=1d.0,multifunction=on
                -device ich9-usb-uhci2,masterbus=u.0,firstport=2,addr=1d.1
                -device ich9-usb-uhci3,masterbus=u.0,firstport=4,addr=1d.2)
            v=1 ;;
        xhci) controllers=(-device qemu-xhci,id=u) ;;
        *) echo "USB: ohci | uhci | ehci | ich9 | xhci" >&2; return 2 ;;
    esac
    keyboard="usb-kbd,id=kbd,bus=$kb,usb_version=$v"
    pointer="usb-mouse,id=pointer,bus=$mouse,usb_version=$v"
}
