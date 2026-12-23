@echo off
setlocal enabledelayedexpansion
rem Compiles the embedded-Suwayomi worker + AndroidCompat shadow classes (suwayomi-src -> suwayomi-classes)
rem with the bundled JRE and ecj, plus the isolated captcha overlay controller replacement
rem (suwayomi-overlay-src -> suwayomi-overlay-classes, kept off the system classpath). The Suwayomi
rem runtime jar stays as-is in bridge\suwayomi\.
set "DIR=%~dp0"
set "JAVA=%DIR%jre\bin\java.exe"
set "RUNTIME_JAR=%DIR%suwayomi\Suwayomi-Server-v2.4.2373.jar"
set "XMLPULL=%DIR%suwayomi\libs\xmlpull-1.1.3.4a.jar"
if not exist "%RUNTIME_JAR%" (
  echo Missing %RUNTIME_JAR%
  exit /b 1
)
if not exist "%DIR%suwayomi-classes" mkdir "%DIR%suwayomi-classes"
if exist "%DIR%suwayomi-classes\mikeyomibridge\SuwayomiMain.class" del "%DIR%suwayomi-classes\mikeyomibridge\SuwayomiMain.class"
if exist "%DIR%suwayomi-classes\keiyoushi" rmdir /s /q "%DIR%suwayomi-classes\keiyoushi"
dir /s /b "%DIR%suwayomi-src\*.java" > "%DIR%suwayomi-sources.txt"
"%JAVA%" -jar "%DIR%ecj.jar" -nowarn -encoding UTF-8 -source 17 -target 17 -cp "%RUNTIME_JAR%;%XMLPULL%" -d "%DIR%suwayomi-classes" @"%DIR%suwayomi-sources.txt"
if errorlevel 1 exit /b 1
if not exist "%DIR%suwayomi-classes\mikeyomibridge\SuwayomiMain.class" exit /b 1
if not exist "%DIR%suwayomi-classes\META-INF\services" mkdir "%DIR%suwayomi-classes\META-INF\services"
> "%DIR%suwayomi-classes\META-INF\services\kotlinx.coroutines.internal.MainDispatcherFactory" echo mikeyomibridge.InlineMainDispatcherFactory

rem Shadow-patch KcefWebViewProvider.stopLoading() (no-op instead of NPE when the CEF browser is not
rem attached yet, so cleanup in TachiyomiX's WebView helper never masks the original captcha error).
if exist "%DIR%suwayomi-patch\JarPatch.java" (
  if not exist "%DIR%suwayomi-patch\classes" mkdir "%DIR%suwayomi-patch\classes"
  "%JAVA%" -jar "%DIR%ecj.jar" -nowarn -encoding UTF-8 -source 17 -target 17 -cp "%RUNTIME_JAR%" -d "%DIR%suwayomi-patch\classes" "%DIR%suwayomi-patch\JarPatch.java"
  if errorlevel 1 exit /b 1
  "%JAVA%" -cp "%DIR%suwayomi-patch\classes;%RUNTIME_JAR%" JarPatch patch "%RUNTIME_JAR%" "xyz/nulldev/androidcompat/webkit/KcefWebViewProvider" stopLoading "()V" "%DIR%suwayomi-classes"
  if errorlevel 1 exit /b 1
)

rem Captcha overlay controller replacement (loaded by a dedicated URLClassLoader, see ExtensionClassLoader).
if exist "%DIR%suwayomi-overlay-src\keiyoushi\c\a.java" (
  if not exist "%DIR%suwayomi-overlay-classes" mkdir "%DIR%suwayomi-overlay-classes"
  if exist "%DIR%suwayomi-overlay-classes\keiyoushi\c\a.class" del "%DIR%suwayomi-overlay-classes\keiyoushi\c\a.class"
  "%JAVA%" -jar "%DIR%ecj.jar" -nowarn -encoding UTF-8 -source 17 -target 17 -cp "%RUNTIME_JAR%;%DIR%suwayomi-classes;%XMLPULL%" -d "%DIR%suwayomi-overlay-classes" "%DIR%suwayomi-overlay-src\keiyoushi\c\a.java"
  if errorlevel 1 exit /b 1
  if not exist "%DIR%suwayomi-overlay-classes\keiyoushi\c\a.class" exit /b 1
)
echo Suwayomi worker compiled to %DIR%suwayomi-classes
