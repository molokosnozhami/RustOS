.global memcpy, memmove, memset, memcmp, bcmp
memmove:
cmp rdi, rsi
jbe memcpy
mov rax, rdi
mov rcx, rdx
lea rdi, [rdi + rcx - 1]
lea rsi, [rsi + rcx - 1]
std
rep movsb
cld
ret
memcpy:
mov rax, rdi
mov rcx, rdx
rep movsb
ret
memset:
mov r8, rdi
mov eax, esi
mov rcx, rdx
rep stosb
mov rax, r8
ret
bcmp:
memcmp:
mov rcx, rdx
xor eax, eax
repe cmpsb
je 2f
movzx eax, byte ptr [rdi - 1]
movzx edx, byte ptr [rsi - 1]
sub eax, edx
2: ret
