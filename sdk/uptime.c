#include "rustos.h"

int app_main(int argc, char **argv, char **envp) {
    (void)argc;
    (void)argv;
    (void)envp;
    print("RustOS uptime: ");
    number(time_ms());
    print(" ms\n");
    return 0;
}
