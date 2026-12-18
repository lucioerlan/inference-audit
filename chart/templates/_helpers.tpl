{{- define "audit.name" -}}
{{- printf "%s-audit" .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- end }}
{{- define "audit.selector" -}}
app.kubernetes.io/name: inference-audit
app.kubernetes.io/instance: {{ .Release.Name | quote }}
{{- end }}
