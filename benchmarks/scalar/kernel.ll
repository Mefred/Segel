target triple = "x86_64-unknown-linux-gnu"
define i32 @segel_entry() {
entry:
    br label %loop
loop:
    %i = phi i32 [0, %entry], [%next, %loop]
    %h = phi i32 [1, %entry], [%sum, %loop]
    %sh1 = shl i32 %h, 13
    %x1 = xor i32 %h, %sh1
    %sh2 = lshr i32 %x1, 17
    %x2 = xor i32 %x1, %sh2
    %sh3 = shl i32 %x2, 5
    %x3 = xor i32 %x2, %sh3
    %sum = add i32 %x3, %i
    %next = add i32 %i, 1
    %done = icmp eq i32 %next, 12000000
    br i1 %done, label %end, label %loop
end:
    %bad = icmp ne i32 %sum, 3070329351
    %result = zext i1 %bad to i32
    ret i32 %result
}
