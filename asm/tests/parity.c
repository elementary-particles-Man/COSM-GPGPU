#include <stdint.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
extern void cosm_asm_increment_u32(uint32_t *, size_t);
int main(void) {
    uint32_t v[1026];
    cosm_asm_increment_u32(NULL,0);
    for(size_t n=0;n<=1024;n++) {
        for(size_t i=0;i<1026;i++) v[i]=(uint32_t)(i*2654435761u);
        v[1]=UINT32_MAX;
        cosm_asm_increment_u32(v+1,n);
        for(size_t i=0;i<1026;i++) {
            uint32_t expected=i==1?UINT32_MAX:(uint32_t)(i*2654435761u);
            if(i>=1 && i<=n) expected+=1u;
            if(v[i]!=expected) return 1;
        }
    }
    puts("PASS: 1025 lengths, wrapping, zero length, both guards");
    return 0;
}
