# Drop-in CMake package config for prebuilt melee-status C release archives.
#
# Usage:
#   list(APPEND CMAKE_PREFIX_PATH "/path/to/melee-status-c-<target>")
#   find_package(MeleeStatus REQUIRED)
#   target_link_libraries(my_app PRIVATE MeleeStatus::static)  # or MeleeStatus::shared

get_filename_component(_ms_root "${CMAKE_CURRENT_LIST_DIR}/../../.." ABSOLUTE)

if(NOT TARGET MeleeStatus::static)
    if(WIN32 AND MSVC)
        set(_ms_static_lib "${_ms_root}/lib/melee_status.lib")
    else()
        set(_ms_static_lib "${_ms_root}/lib/libmelee_status.a")
    endif()
    if(EXISTS "${_ms_static_lib}")
        add_library(MeleeStatus::static STATIC IMPORTED)
        set_target_properties(MeleeStatus::static PROPERTIES
            IMPORTED_LOCATION "${_ms_static_lib}"
            INTERFACE_INCLUDE_DIRECTORIES "${_ms_root}/include"
            INTERFACE_COMPILE_DEFINITIONS "MELEE_STATUS_STATIC"
        )
        if(WIN32)
            set_property(TARGET MeleeStatus::static APPEND PROPERTY INTERFACE_LINK_LIBRARIES ws2_32 userenv bcrypt ntdll)
        else()
            set_property(TARGET MeleeStatus::static APPEND PROPERTY INTERFACE_LINK_LIBRARIES pthread dl m)
        endif()
    endif()
endif()

if(NOT TARGET MeleeStatus::shared)
    if(WIN32 AND MSVC)
        set(_ms_shared_lib "${_ms_root}/lib/melee_status.dll")
        set(_ms_import_lib "${_ms_root}/lib/melee_status.dll.lib")
    elseif(APPLE)
        set(_ms_shared_lib "${_ms_root}/lib/libmelee_status.dylib")
    else()
        set(_ms_shared_lib "${_ms_root}/lib/libmelee_status.so")
    endif()
    if(EXISTS "${_ms_shared_lib}")
        add_library(MeleeStatus::shared SHARED IMPORTED)
        set_target_properties(MeleeStatus::shared PROPERTIES
            IMPORTED_LOCATION "${_ms_shared_lib}"
            INTERFACE_INCLUDE_DIRECTORIES "${_ms_root}/include"
        )
        if(DEFINED _ms_import_lib AND EXISTS "${_ms_import_lib}")
            set_target_properties(MeleeStatus::shared PROPERTIES IMPORTED_IMPLIB "${_ms_import_lib}")
        endif()
    endif()
endif()

if(NOT TARGET MeleeStatus::MeleeStatus)
    if(TARGET MeleeStatus::static)
        add_library(MeleeStatus::MeleeStatus ALIAS MeleeStatus::static)
    elseif(TARGET MeleeStatus::shared)
        add_library(MeleeStatus::MeleeStatus ALIAS MeleeStatus::shared)
    endif()
endif()

unset(_ms_root)
unset(_ms_static_lib)
unset(_ms_shared_lib)
unset(_ms_import_lib)
