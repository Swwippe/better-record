# The `cmake` crate replaces CMake's own release flags for Visual Studio, and
# leaves the optimisation out: whisper.cpp would be ten times slower.
if(MSVC)
  string(APPEND CMAKE_C_FLAGS_RELEASE " /O2 /Ob2 /DNDEBUG")
  string(APPEND CMAKE_CXX_FLAGS_RELEASE " /O2 /Ob2 /DNDEBUG")
endif()
