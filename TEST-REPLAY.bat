@echo off
rem Instant replay test: records normally and also saves the last 2 minutes.
set BR_REPLAY_MINUTES=2
call "%~dp0RUN-ME.bat"
