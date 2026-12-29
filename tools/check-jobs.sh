# Sourced by test-shell.sh with a clean interactive prompt.
# Keep the lists of IDs on the host: the guest has no brace expansion.
spawn_batch='for x in a b c d e f g h i j; do for y in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do sleep 1800 & done; done'
job_ids(){
    mapfile -t ids < <(sed -nE 's/.*\[([0-9]+)\] Running sleep$/\1/p' <<<"$response")
}
kill_jobs(){
    local first
    local cmds=
    for ((first=0;first<${#ids[@]};first+=100)); do
        cmds+="for id in ${ids[*]:first:100}; do kill \$id; done; "
    done
    # Deliberately do not poll between exits: exercise the kernel receipt queue.
    cmd "${cmds}mem -v" "tasks=1 handles=3 statuses=${#ids[@]}" 40
    [[ $(grep -c 'Done(143) sleep' <<<"$response") == "${#ids[@]}" ]] || fail 'all notices'
}
many_jobs(){
    local -a ids
    local long first last before
    meters
    before=$meter
    cmd "$spawn_batch" 'Running sleep' 50
    job_ids
    [[ ${#ids[@]} == 200 ]] || fail '200 concurrent jobs'
    first=${ids[0]}
    last=${ids[199]}
    cmd 'mem -v' 'tasks=201 handles=603 statuses=0'
    echo "$bus: ${response#*BIOS }"
    cmd "stop $last" "[$last] Stopped sleep"
    cmd 'jobs | grep Stopped | wc -l' $'\n1\n'
    cmd "bg $last" "[$last] Running sleep"
    cmd 'jobs | wc -l' $'\n200\n'
    cmd 'jobs' "[$first] Running sleep"
    [[ $(grep -c 'Running sleep' <<<"$response") == 200 ]] || fail 'all active jobs'
    cmd 'sleep 300 | no-such-command | cat' 'not found'
    cmd 'mem -v' 'tasks=201 handles=603 statuses=0'
    kill_jobs
    cmd "wait $first; echo \$?" $'\n143\n'
    cmd "wait $last; echo \$?" $'\n143\n'
    cmd "wait $first" 'no such job'
    cmd wait
    meters
    [[ $before == "$meter" ]] || fail "resources before 200 jobs: $before"

    # Grow a command through the live table and pending results. The prompt
    # permanently keeps its enlarged buffer, so compare after a fresh boot.
    cmd 'sleep 300 & sleep 300 &' 'Running sleep'
    job_ids
    cmd "kill ${ids[0]}" 'Done(143)'
    printf -v long '%05000d' 1
    cmd "echo $long | wc -c" $'\n5001\n'
    cmd "wait ${ids[0]}; echo \$?" $'\n143\n'
    cmd "kill ${ids[1]}; wait" rustos
    cmd 'mem -v' 'tasks=1 handles=3 statuses=0'
    cmd reboot 'RustFS mounted on /'
    meters
    [[ $before == "$meter" ]] || fail 'reboot'
    echo "PASS $bus 200 live jobs, piped listing, burst exits, wait, line growth and reclamation"
}
small_ram_jobs(){
    local -a ids
    local before
    boot "$disk" "$bus" 16
    meters
    before=$meter
    cmd "$spawn_batch" 'out of memory' 50
    job_ids
    (( ${#ids[@]} > 24 && ${#ids[@]} < 200 )) || fail 'real memory pressure'
    cmd 'mem -v' "tasks=$((1+${#ids[@]})) handles=$((3*(1+${#ids[@]}))) statuses=0"
    echo "$bus under memory pressure: ${response#*BIOS }"
    kill_jobs
    cmd wait
    cmd 'echo usable | cat' $'\nusable\n'
    meters
    [[ $before == "$meter" ]] || fail "resources after OOM: $before"
    close_vm
    echo "PASS $bus 16 MiB, ${#ids[@]} jobs before OOM, cleanup and reuse"
}

# Optional long run: fill the 512 MiB guest itself. Use bounded command
# batches, including during cleanup: a new process may no longer fit.
full_ram_jobs(){
    local -a ids all=()
    local before start total
    local guest_timeout=900s
    boot "$disk" "$bus" 512
    meters
    before=$meter
    while :; do
        cmd "$spawn_batch" rustos 60
        job_ids
        all+=("${ids[@]}")
        echo "$bus: ${#all[@]} concurrent sleep jobs"
        [[ $response != *'out of memory'* ]] || break
        (( ${#ids[@]} == 200 )) || fail 'unexpected launch failure'
    done
    total=${#all[@]}
    (( total > 200 )) || fail '512 MiB capacity'
    cmd 'mem -v' "tasks=$((total+1)) handles=$((3*(total+1))) statuses=0"
    echo "$bus full 512 MiB: ${response#*BIOS }"
    for ((start=0;start<total;start+=100)); do
        ids=("${all[@]:start:100}")
        cmd "for id in ${ids[*]}; do kill \$id; done" 'Done(143)' 60
        [[ $(grep -c 'Done(143) sleep' <<<"$response") == "${#ids[@]}" ]] || fail 'lost job'
    done
    cmd "wait ${all[0]}; echo \$?" $'\n143\n'
    cmd "wait ${all[total-1]}; echo \$?" $'\n143\n'
    cmd wait
    cmd 'echo usable | cat' $'\nusable\n'
    meters
    [[ $before == "$meter" ]] || fail "resources after OOM: $before"
    close_vm
    echo "PASS $bus 512 MiB, $total simultaneous jobs until OOM, reclaim and reuse"
}
