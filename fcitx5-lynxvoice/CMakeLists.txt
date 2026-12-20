cmake_minimum_required(VERSION 3.16)
project(fcitx5-lynxvoice VERSION 0.1.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(Fcitx5Core REQUIRED)
find_package(Fcitx5Config REQUIRED)
find_package(Fcitx5Utils REQUIRED)

include("${FCITX_INSTALL_CMAKECONFIG_DIR}/Fcitx5Utils/Fcitx5CompilerSettings.cmake")

add_library(fcitx5-lynxvoice MODULE
    src/lynxvoice.cpp
)
set_target_properties(fcitx5-lynxvoice PROPERTIES
    PREFIX ""
    CXX_VISIBILITY_PRESET hidden
    VISIBILITY_INLINES_HIDDEN ON
)
target_include_directories(fcitx5-lynxvoice PRIVATE src)
target_compile_options(fcitx5-lynxvoice PRIVATE -Wall -Wextra -Werror)
target_link_libraries(fcitx5-lynxvoice PRIVATE
    Fcitx5::Core
    Fcitx5::Config
    Fcitx5::Utils
)

configure_file(
    "${CMAKE_CURRENT_SOURCE_DIR}/lynxvoice.conf.in"
    "${CMAKE_CURRENT_BINARY_DIR}/lynxvoice.conf"
    @ONLY
)

# Also stage addon metadata in fcitx's expected addon/ directory for isolated tests.
file(MAKE_DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}/addon-data/addon")
add_custom_command(
    OUTPUT "${CMAKE_CURRENT_BINARY_DIR}/addon-data/addon/lynxvoice.conf"
    COMMAND ${CMAKE_COMMAND} -E copy_if_different
        "${CMAKE_CURRENT_BINARY_DIR}/lynxvoice.conf"
        "${CMAKE_CURRENT_BINARY_DIR}/addon-data/addon/lynxvoice.conf"
    DEPENDS "${CMAKE_CURRENT_BINARY_DIR}/lynxvoice.conf"
)
add_custom_target(lynxvoice_addon_conf ALL
    DEPENDS "${CMAKE_CURRENT_BINARY_DIR}/addon-data/addon/lynxvoice.conf"
)

include(GNUInstallDirs)
install(TARGETS fcitx5-lynxvoice DESTINATION "${CMAKE_INSTALL_LIBDIR}/fcitx5")
install(FILES "${CMAKE_CURRENT_BINARY_DIR}/lynxvoice.conf"
        DESTINATION "${CMAKE_INSTALL_DATADIR}/fcitx5/addon")

enable_testing()

add_executable(test_ndjson tests/test_ndjson.cpp)
target_include_directories(test_ndjson PRIVATE src)
target_compile_options(test_ndjson PRIVATE -Wall -Wextra -Werror)
add_test(NAME test_ndjson COMMAND test_ndjson)

find_package(Fcitx5ModuleTestFrontend QUIET)
find_package(Fcitx5ModuleTestIM QUIET)
if(Fcitx5ModuleTestFrontend_FOUND AND Fcitx5ModuleTestIM_FOUND)
    add_executable(test_e2e tests/test_e2e.cpp)
    target_include_directories(test_e2e PRIVATE src)
    target_compile_options(test_e2e PRIVATE -Wall -Wextra -Werror)
    target_link_libraries(test_e2e PRIVATE
        Fcitx5::Core
        Fcitx5::Config
        Fcitx5::Utils
        Fcitx5::Module::TestFrontend
        Fcitx5::Module::TestIM
    )
    target_compile_definitions(test_e2e PRIVATE
        LYNXVOICE_BUILD_DIR="${CMAKE_CURRENT_BINARY_DIR}"
        LYNXVOICE_ADDON_DATA_DIR="${CMAKE_CURRENT_BINARY_DIR}/addon-data"
    )
    add_dependencies(test_e2e fcitx5-lynxvoice lynxvoice_addon_conf)
    add_test(NAME test_e2e COMMAND test_e2e)
endif()
