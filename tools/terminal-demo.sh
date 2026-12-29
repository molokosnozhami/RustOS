# RustOS: sh /demo notes
mkdir "$1" || exit 1
cd "$1" || exit 1
NAME="старый ПК"
echo "Привет, $NAME" > log
echo "ещё строка" >> log
cat log | grep "ПК" | wc -l
cat missing 2> errors || echo "Файл не найден"
for item in один два три
do
    echo "$item" >> log
done
head -n 2 log
sleep 30 &
jobs
stop $!
bg $!
kill $!
wait $!
echo "wait=$?"
if [ -f errors ]; then cat errors; else exit 2; fi
echo "$#:$1" "$@"
while true; do
    for part in a b; do
        if [ "$part" = a ]; then continue; fi
        echo "loop=$part"
    done
    break
done
exit 7
