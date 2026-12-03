#define _POSIX_C_SOURCE 200809L
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <time.h>
#include <stdalign.h>
typedef void (*op)(uint8_t *,const uint8_t *,size_t);
extern void cosm_cse_xor_avx2(uint8_t *,const uint8_t *,size_t);
extern void cosm_cse_xor_avx512(uint8_t *,const uint8_t *,size_t);
__attribute__((noinline)) static void compiler_xor(uint8_t *restrict d,const uint8_t *restrict s,size_t n){for(size_t i=0;i<n;i++)d[i]^=s[i];}
static uint64_t rng=0x94d049bb133111ebULL;
static uint8_t byte(void){rng^=rng<<13;rng^=rng>>7;rng^=rng<<17;return rng;}
static uint64_t ns(void){struct timespec t;clock_gettime(CLOCK_MONOTONIC_RAW,&t);return (uint64_t)t.tv_sec*1000000000+t.tv_nsec;}
static int cmp(const void *a,const void *b){double x=*(const double*)a,y=*(const double*)b;return (x>y)-(x<y);}
int main(void){
 if(!__builtin_cpu_supports("avx2")||!__builtin_cpu_supports("avx512f")){puts("SKIP: ISA unsupported");return 77;}
 alignas(64) uint8_t a[4224],b[4224],k[4224],original[4224],saved_k[4224];
 op f[]={compiler_xor,cosm_cse_xor_avx2,cosm_cse_xor_avx512};const char *names[]={"compiler_c_native","avx2_asm","avx512_asm"};
 for(size_t n=0;n<=4096;n++)for(size_t off=0;off<64;off+=7){for(size_t i=0;i<sizeof a;i++){original[i]=byte();k[i]=byte();}memcpy(saved_k,k,sizeof k);memcpy(b,original,sizeof b);for(size_t i=0;i<n;i++)b[off+i]^=k[63-off+i];for(int j=0;j<3;j++){memcpy(a,original,sizeof a);f[j](a+off,k+63-off,n);if(memcmp(a,b,sizeof a)||memcmp(k,saved_k,sizeof k)){fprintf(stderr,"FAIL %s %zu %zu\n",names[j],n,off);return 1;}f[j](a+off,k+63-off,n);if(memcmp(a,original,sizeof a))return 2;}}
 for(int j=0;j<3;j++)f[j](NULL,NULL,0);
 puts("PASS: 4097 lengths x 10 offsets x 3 paths; full-buffer canaries, immutable source, roundtrip, null zero length");
 const size_t sizes[]={1280,4096};const int iters=200000;double times[3][9];
 for(int z=0;z<2;z++){size_t n=sizes[z];for(int r=0;r<9;r++){for(int j=0;j<3;j++){int m=(j+r)%3;for(int i=0;i<2000;i++)f[m](a,k,n);uint64_t start=ns();for(int i=0;i<iters;i++)f[m](a,k,n);times[m][r]=(double)(ns()-start)/iters;}}for(int j=0;j<3;j++){printf("%zu,%s,raw_ns_per_call",n,names[j]);for(int r=0;r<9;r++)printf(",%.3f",times[j][r]);qsort(times[j],9,sizeof(double),cmp);printf(",median=%.3f\n",times[j][4]);}}
 return 0;
}
