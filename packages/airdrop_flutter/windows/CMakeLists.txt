cmake_minimum_required(VERSION 3.14)

set(PROJECT_NAME "airdrop_flutter")
project(${PROJECT_NAME} LANGUAGES CXX)

include("${CMAKE_CURRENT_SOURCE_DIR}/../cargokit/cmake/cargokit.cmake")

apply_cargokit(${PROJECT_NAME} ../../../native/airdrop_cli airdrop_cli airdrop_scanner_new)

set(airdrop_flutter_bundled_libraries
  "${${PROJECT_NAME}_cargokit_lib}"
  PARENT_SCOPE
)
