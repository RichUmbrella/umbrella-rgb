#pragma once
#include <cstdio>
#include <cstddef>
inline void rec(const char* kind, int addr, const unsigned char* d, size_t n){
  printf("%s %02X", kind, addr & 0xFF);
  for(size_t i=0;i<n;i++) printf(" %02X", d[i]);
  printf("\n");
}
