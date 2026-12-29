/* Saves the profile every two seconds, because page programs are ended by force. */
#include <windows.h>
int __llvm_profile_runtime;
void __llvm_profile_initialize(void);
int __llvm_profile_write_file(void);
static DWORD WINAPI save(LPVOID p) { for (;;) { Sleep(2000); __llvm_profile_write_file(); } return 0; }
__attribute__((constructor)) static void start(void) { __llvm_profile_initialize(); CreateThread(0, 0, save, 0, 0, 0); }
